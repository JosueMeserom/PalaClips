use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use slint::wgpu_30::{WGPUConfiguration, WGPUSettings, wgpu};
use slint::{ComponentHandle, Image, Weak};
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, LUID};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{Interface, Result};

use crate::surface::{Converter, Target};
use crate::ui::MainWindow;
use crate::video::{Failure, Player};

const BUFFERS: usize = 3;

thread_local! {
    static DEVICE: RefCell<Option<wgpu::Device>> = const { RefCell::new(None) };
}

pub fn select_renderer() -> std::result::Result<(), Failure> {
    let mut settings = WGPUSettings::default();
    settings.backends = wgpu::Backends::DX12;
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("femtovg-wgpu".into())
        .require_wgpu_30(WGPUConfiguration::Automatic(settings))
        .select()?;
    Ok(())
}

pub fn watch_device(window: &MainWindow) -> std::result::Result<(), Failure> {
    window
        .window()
        .set_rendering_notifier(|state, api| match (state, api) {
            (slint::RenderingState::RenderingSetup, slint::GraphicsAPI::WGPU30 { device, .. }) => {
                DEVICE.set(Some(device.clone()))
            }
            (slint::RenderingState::RenderingTeardown, _) => DEVICE.set(None),
            _ => {}
        })?;
    Ok(())
}

fn adapter_index(wanted: LUID) -> Option<u32> {
    // SAFETY: factory and adapters are released when they go out of scope.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        (0..)
            .map_while(|index| Some((index, factory.EnumAdapters(index).ok()?)))
            .find(|(_, adapter)| {
                adapter
                    .GetDesc()
                    .is_ok_and(|description| description.AdapterLuid == wanted)
            })
            .map(|(index, _)| index)
    }
}

pub fn play(window: &MainWindow, file: String) -> Option<Player> {
    let device = DEVICE.with_borrow(Clone::clone)?;
    // SAFETY: the device is alive and only read here.
    let luid = unsafe {
        let hal = device.as_hal::<wgpu::hal::api::Dx12>()?;
        hal.raw_device().GetAdapterLuid()
    };
    let adapter = adapter_index(luid)?;
    let weak = window.as_weak();
    Some(Player::start(
        None,
        file,
        Some(adapter),
        Box::new(move |decoder, input| {
            Ok(Box::new(SharedTextures::new(
                decoder, &device, weak, input,
            )?))
        }),
    ))
}

struct Buffer {
    view: ID3D11VideoProcessorOutputView,
    texture: wgpu::Texture,
}

struct SharedTextures {
    converter: Converter,
    context: ID3D11DeviceContext,
    done: ID3D11Query,
    buffers: Vec<Buffer>,
    next: usize,
    window: Weak<MainWindow>,
    displayed: Arc<AtomicU32>,
}

impl SharedTextures {
    fn new(
        decoder: &ID3D11Device,
        device: &wgpu::Device,
        window: Weak<MainWindow>,
        input: (u32, u32),
    ) -> std::result::Result<Self, Failure> {
        let size = (input.0 / 2, input.1 / 2);
        let converter = Converter::new(decoder, input, size)?;
        let buffers = (0..BUFFERS)
            .map(|_| Buffer::new(decoder, device, &converter, size))
            .collect::<std::result::Result<Vec<_>, Failure>>()?;
        let mut done = None;
        // SAFETY: the descriptor and the out-pointer are valid for the call.
        let context = unsafe {
            decoder.CreateQuery(
                &D3D11_QUERY_DESC {
                    Query: D3D11_QUERY_EVENT,
                    MiscFlags: 0,
                },
                Some(&mut done),
            )?;
            decoder.GetImmediateContext()?
        };
        Ok(Self {
            converter,
            context,
            done: done.ok_or("no query")?,
            buffers,
            next: 0,
            window,
            displayed: Arc::new(AtomicU32::new(0)),
        })
    }

    fn finish(&self) -> Result<()> {
        // SAFETY: the query belongs to this context and the result is a BOOL-sized value.
        unsafe {
            self.context.End(&self.done);
            self.context.Flush();
            let mut ready = 0i32;
            while ready == 0 {
                self.context.GetData(
                    &self.done,
                    Some((&raw mut ready).cast()),
                    size_of::<i32>() as u32,
                    0,
                )?;
                std::thread::yield_now();
            }
        }
        Ok(())
    }
}

impl Target for SharedTextures {
    fn show(&mut self, texture: &ID3D11Texture2D, slice: u32) -> Result<()> {
        let buffer = &self.buffers[self.next];
        self.next = (self.next + 1) % self.buffers.len();
        self.converter.convert(texture, slice, &buffer.view)?;
        self.finish()?;
        let image = buffer.texture.clone();
        let displayed = self.displayed.clone();
        self.window
            .upgrade_in_event_loop(move |window| match Image::try_from(image) {
                Ok(image) => {
                    window.set_frame(image);
                    displayed.fetch_add(1, Ordering::Relaxed);
                }
                Err(error) => println!("video: error {error}"),
            })
            .ok();
        Ok(())
    }

    fn displayed(&self) -> Option<u32> {
        Some(self.displayed.load(Ordering::Relaxed))
    }
}

impl Buffer {
    fn new(
        decoder: &ID3D11Device,
        device: &wgpu::Device,
        converter: &Converter,
        size: (u32, u32),
    ) -> std::result::Result<Self, Failure> {
        let mut shared = None;
        let description = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0)
                as u32,
        };
        // SAFETY: the descriptor is complete and the out-pointer is valid.
        unsafe { decoder.CreateTexture2D(&description, None, Some(&mut shared)) }?;
        let shared = shared.ok_or("no shared texture")?;
        let resource = open_in_dx12(&shared, device)?;
        let extent = wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        };
        // SAFETY: the resource was opened on this device and matches the descriptor below.
        let texture = unsafe {
            let hal = wgpu::hal::dx12::Device::texture_from_raw(
                resource,
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureDimension::D2,
                extent,
                1,
                1,
            );
            device.create_texture_from_hal::<wgpu::hal::api::Dx12>(
                hal,
                &wgpu::TextureDescriptor {
                    label: Some("video"),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                },
                wgpu::TextureUses::UNINITIALIZED,
            )
        };
        Ok(Self {
            view: converter.output(&shared)?,
            texture,
        })
    }
}

fn open_in_dx12(
    shared: &ID3D11Texture2D,
    device: &wgpu::Device,
) -> std::result::Result<ID3D12Resource, Failure> {
    // SAFETY: the NT handle is closed after the resource is opened on the same adapter.
    unsafe {
        let handle: HANDLE =
            shared
                .cast::<IDXGIResource1>()?
                .CreateSharedHandle(None, GENERIC_ALL.0, None)?;
        let mut resource = None;
        let opened = device
            .as_hal::<wgpu::hal::api::Dx12>()
            .ok_or("no Direct3D 12 device")?
            .raw_device()
            .OpenSharedHandle(handle, &mut resource);
        CloseHandle(handle)?;
        opened?;
        resource.ok_or_else(|| "no shared resource".into())
    }
}
