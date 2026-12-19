use std::collections::HashMap;

use palaclips_engine::config::AudioSettings;
use palaclips_engine::events::Localized;
use palaclips_engine::library::{CompressCodec, CompressPlan, SourceInfo};

use crate::clips::ClipMix;
use crate::compress::{PlanInput, PlanView, ProbeView};
use crate::view::mix::{CompressMix, compress_mix, opening_mix};
use crate::view::tracks::kind_of_title;

const BYTES_PER_MB: f64 = 1_000_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Discord,
    NitroBasic,
    Nitro,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompressOptions {
    pub preset: Preset,
    pub free_mb: f64,
    pub codec: CompressCodec,
    pub all_tracks: bool,
}

impl Default for CompressOptions {
    fn default() -> Self {
        Self {
            preset: Preset::Discord,
            free_mb: 100.0,
            codec: CompressCodec::H264,
            all_tracks: false,
        }
    }
}

impl CompressOptions {
    pub fn target_bytes(&self) -> u64 {
        let megabytes = match self.preset {
            Preset::Discord => 20.0,
            Preset::NitroBasic => 50.0,
            Preset::Nitro => 500.0,
            Preset::Other => self.free_mb,
        };
        (megabytes * BYTES_PER_MB).round() as u64
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum DraftMix {
    #[default]
    Stored,
    Chosen(Option<CompressMix>),
}

#[derive(Debug, Clone, Default)]
pub struct DraftRequest {
    pub path: String,
    pub start_secs: f64,
    pub end_secs: Option<f64>,
    pub mix: DraftMix,
}

#[derive(Debug, Clone)]
pub struct Draft {
    pub key: u32,
    pub path: String,
    pub name: String,
    pub start_secs: f64,
    pub end_secs: Option<f64>,
    pub source: Option<SourceInfo>,
    pub mix: Option<CompressMix>,
    pub view: Option<PlanView>,
    pub error: Option<Localized>,
    revision: u32,
}

impl Draft {
    pub fn plan_input(&self, options: &CompressOptions) -> PlanInput {
        let audio = self.mix.as_ref().map(|mix| {
            if options.all_tracks {
                mix.all.clone()
            } else {
                mix.single.clone()
            }
        });
        PlanInput {
            path: self.path.clone(),
            target_bytes: options.target_bytes(),
            codec: options.codec,
            all_tracks: options.all_tracks,
            audio,
            start_secs: self.start_secs,
            end_secs: self.end_secs,
        }
    }

    fn revise(&mut self) -> Ticket {
        self.revision += 1;
        Ticket {
            key: self.key,
            revision: self.revision,
        }
    }

    fn plan_job(&mut self, options: &CompressOptions) -> Option<PlanJob> {
        self.source.as_ref()?;
        Some(PlanJob {
            ticket: self.revise(),
            input: self.plan_input(options),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    key: u32,
    revision: u32,
}

#[derive(Debug, Clone)]
pub struct ProbeJob {
    pub key: u32,
    pub path: String,
    pub mix: DraftMix,
}

#[derive(Debug, Clone)]
pub struct PlanJob {
    pub ticket: Ticket,
    pub input: PlanInput,
}

#[derive(Debug, Clone)]
pub struct PreviewJob {
    pub ticket: Ticket,
    pub plan: CompressPlan,
    pub codec: CompressCodec,
    pub duration_secs: f64,
}

#[derive(Debug, Default)]
pub struct Drafts {
    options: CompressOptions,
    drafts: Vec<Draft>,
    last_key: u32,
    thumbnails: HashMap<String, String>,
}

impl Drafts {
    pub fn options(&self) -> &CompressOptions {
        &self.options
    }

    pub fn all(&self) -> &[Draft] {
        &self.drafts
    }

    pub fn thumbnail_of(&self, path: &str) -> Option<&str> {
        self.thumbnails.get(path).map(String::as_str)
    }

    pub fn add(&mut self, requests: Vec<DraftRequest>) -> Vec<ProbeJob> {
        requests
            .into_iter()
            .map(|request| {
                self.last_key += 1;
                self.drafts.push(Draft {
                    key: self.last_key,
                    name: file_name(&request.path).to_owned(),
                    path: request.path.clone(),
                    start_secs: request.start_secs,
                    end_secs: request.end_secs,
                    source: None,
                    mix: None,
                    view: None,
                    error: None,
                    revision: 0,
                });
                ProbeJob {
                    key: self.last_key,
                    path: request.path,
                    mix: request.mix,
                }
            })
            .collect()
    }

    pub fn probed(
        &mut self,
        key: u32,
        probe: Result<(ProbeView, Option<CompressMix>), Localized>,
    ) -> Option<PlanJob> {
        let draft = self.drafts.iter_mut().find(|draft| draft.key == key)?;
        match probe {
            Ok((probe, mix)) => {
                if let Some(thumbnail) = probe.thumbnail {
                    self.thumbnails.insert(draft.path.clone(), thumbnail);
                }
                draft.source = Some(probe.source);
                draft.mix = mix;
                draft.plan_job(&self.options)
            }
            Err(error) => {
                draft.error = Some(error);
                None
            }
        }
    }

    pub fn planned(&mut self, ticket: Ticket, plan: Result<PlanView, Localized>) {
        if let Some(draft) = self.current(ticket) {
            (draft.view, draft.error) = match plan {
                Ok(view) => (Some(view), None),
                Err(error) => (None, Some(error)),
            };
        }
    }

    pub fn set_options(&mut self, options: CompressOptions) -> Vec<PlanJob> {
        self.options = options;
        self.drafts
            .iter_mut()
            .filter_map(|draft| draft.plan_job(&self.options))
            .collect()
    }

    pub fn edit_plan(&mut self, key: u32, plan: CompressPlan) -> Option<PreviewJob> {
        let draft = self.drafts.iter_mut().find(|draft| draft.key == key)?;
        let view = draft.view.as_mut()?;
        view.plan = plan.clone();
        let duration_secs = view.duration_secs;
        Some(PreviewJob {
            ticket: draft.revise(),
            plan,
            codec: self.options.codec,
            duration_secs,
        })
    }

    pub fn mark_missing(&mut self, removed: &[String]) {
        for draft in &mut self.drafts {
            if removed.contains(&draft.path) {
                draft.revise();
                draft.view = None;
                draft.error = Some(Localized::new("file_missing"));
            }
        }
    }

    pub fn remove(&mut self, keys: &[u32]) {
        self.drafts.retain(|draft| !keys.contains(&draft.key));
    }

    fn current(&mut self, ticket: Ticket) -> Option<&mut Draft> {
        self.drafts
            .iter_mut()
            .find(|draft| draft.key == ticket.key && draft.revision == ticket.revision)
    }
}

pub fn stored_mix(
    stored: Option<ClipMix>,
    titles: &[String],
    audio: Option<&AudioSettings>,
    mute_full_mix: bool,
) -> Option<CompressMix> {
    let opened = opening_mix(titles.len(), Some(stored?));
    let kinds: Vec<_> = titles
        .iter()
        .map(|title| kind_of_title(title, audio))
        .collect();
    compress_mix(&kinds, &opened, mute_full_mix)
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use palaclips_engine::library::AudioSelection;

    use super::*;
    use crate::clips::TrackMix;
    use crate::compress::preview;
    use crate::view::mix::FULL_VOLUME;

    const PATH: &str = r"C:\Clips\a.mp4";

    fn probe() -> ProbeView {
        ProbeView {
            source: SourceInfo {
                duration_secs: 30.0,
                width: 1920,
                height: 1080,
                fps: 60.0,
                hdr: false,
                audio_tracks: vec!["Mix complet".into(), "Discord".into()],
                size_bytes: 90_000_000,
            },
            thumbnail: Some("a.jpg".into()),
        }
    }

    fn plan(video_kbps: u32) -> CompressPlan {
        CompressPlan {
            width: 1280,
            height: 720,
            fps: 60,
            video_kbps,
            audio_kbps: 128,
            audio_tracks: 1,
            copy_bytes: None,
        }
    }

    fn view(video_kbps: u32) -> PlanView {
        preview(plan(video_kbps), CompressCodec::H264, 30.0)
    }

    fn request() -> DraftRequest {
        DraftRequest {
            path: PATH.into(),
            ..DraftRequest::default()
        }
    }

    fn shown_kbps(drafts: &Drafts) -> Option<u32> {
        let view = drafts.all()[0].view.as_ref()?;
        Some(view.plan.video_kbps)
    }

    fn error_code(drafts: &Drafts) -> Option<&'static str> {
        drafts.all()[0].error.as_ref().map(|error| error.code)
    }

    fn planned_draft() -> Drafts {
        let mut drafts = Drafts::default();
        let key = drafts.add(vec![request()])[0].key;
        let job = drafts.probed(key, Ok((probe(), None))).expect("plan");
        drafts.planned(job.ticket, Ok(view(5000)));
        drafts
    }

    #[test]
    fn an_added_clip_is_probed_then_planned() {
        let mut drafts = Drafts::default();
        let probes = drafts.add(vec![DraftRequest {
            start_secs: 2.0,
            end_secs: Some(12.0),
            ..request()
        }]);
        assert_eq!(drafts.all()[0].name, "a.mp4");
        assert_eq!(probes[0].mix, DraftMix::Stored);
        let job = drafts.probed(probes[0].key, Ok((probe(), None)));
        let job = job.expect("plan");
        assert_eq!(job.input.target_bytes, 20_000_000);
        assert_eq!(job.input.start_secs, 2.0);
        assert_eq!(job.input.end_secs, Some(12.0));
        assert_eq!(drafts.thumbnail_of(PATH), Some("a.jpg"));
        drafts.planned(job.ticket, Ok(view(5000)));
        assert_eq!(shown_kbps(&drafts), Some(5000));
    }

    #[test]
    fn a_clip_that_cannot_be_read_shows_why() {
        let mut drafts = Drafts::default();
        let key = drafts.add(vec![request()])[0].key;
        let failure = Err(Localized::new("file_missing"));
        assert!(drafts.probed(key, failure).is_none());
        assert_eq!(error_code(&drafts), Some("file_missing"));
        assert!(drafts.set_options(CompressOptions::default()).is_empty());
    }

    #[test]
    fn a_plan_for_older_options_is_ignored() {
        let mut drafts = planned_draft();
        let older = drafts.set_options(CompressOptions::default()).remove(0);
        let options = CompressOptions {
            preset: Preset::Other,
            free_mb: 8.5,
            ..CompressOptions::default()
        };
        let latest = drafts.set_options(options).remove(0);
        assert_eq!(latest.input.target_bytes, 8_500_000);
        drafts.planned(latest.ticket, Ok(view(800)));
        drafts.planned(older.ticket, Ok(view(9000)));
        assert_eq!(shown_kbps(&drafts), Some(800));
    }

    #[test]
    fn an_impossible_plan_replaces_the_last_one_with_its_reason() {
        let mut drafts = planned_draft();
        let job = drafts.set_options(CompressOptions::default()).remove(0);
        drafts.planned(job.ticket, Err(Localized::new("clip_too_short")));
        assert_eq!(shown_kbps(&drafts), None);
        assert_eq!(error_code(&drafts), Some("clip_too_short"));
    }

    #[test]
    fn an_edited_plan_shows_at_once_and_outdates_the_one_computed() {
        let mut drafts = planned_draft();
        let computed = drafts.set_options(CompressOptions::default()).remove(0);
        let key = drafts.all()[0].key;
        let job = drafts.edit_plan(key, plan(3000)).expect("preview");
        assert_eq!(shown_kbps(&drafts), Some(3000));
        assert_eq!(job.duration_secs, 30.0);
        drafts.planned(computed.ticket, Ok(view(9000)));
        assert_eq!(shown_kbps(&drafts), Some(3000));
        drafts.planned(job.ticket, Ok(view(3000)));
        let estimated = drafts.all()[0]
            .view
            .as_ref()
            .map(|view| view.estimated_bytes);
        assert_eq!(estimated, Some(view(3000).estimated_bytes));
    }

    #[test]
    fn a_deleted_clip_can_no_longer_be_compressed() {
        let mut drafts = planned_draft();
        drafts.mark_missing(&["other.mp4".into()]);
        assert_eq!(error_code(&drafts), None);
        drafts.mark_missing(&[PATH.into()]);
        assert_eq!(shown_kbps(&drafts), None);
        assert_eq!(error_code(&drafts), Some("file_missing"));
    }

    #[test]
    fn a_plan_ready_after_the_clip_was_deleted_is_ignored() {
        let mut drafts = planned_draft();
        let late = drafts.set_options(drafts.options().clone());
        drafts.mark_missing(&[PATH.into()]);
        drafts.planned(late[0].ticket, Ok(view(3000)));
        assert_eq!(shown_kbps(&drafts), None);
        assert_eq!(error_code(&drafts), Some("file_missing"));
    }

    #[test]
    fn a_removed_draft_ignores_late_answers_and_its_key_is_never_reused() {
        let mut drafts = Drafts::default();
        let first = drafts.add(vec![request()])[0].key;
        drafts.remove(&[first]);
        assert!(drafts.probed(first, Ok((probe(), None))).is_none());
        let second = drafts.add(vec![request()])[0].key;
        assert_ne!(first, second);
    }

    #[test]
    fn the_sound_chosen_in_the_player_follows_the_tracks_kept() {
        let mix = CompressMix {
            single: AudioSelection {
                tracks: vec![1],
                gains: vec![0.5],
            },
            all: AudioSelection {
                tracks: vec![0, 1],
                gains: vec![1.0, 0.5],
            },
        };
        let mut drafts = Drafts::default();
        let key = drafts.add(vec![request()])[0].key;
        let job = drafts.probed(key, Ok((probe(), Some(mix.clone()))));
        assert_eq!(job.and_then(|job| job.input.audio), Some(mix.single));
        let jobs = drafts.set_options(CompressOptions {
            all_tracks: true,
            ..CompressOptions::default()
        });
        assert_eq!(jobs[0].input.audio, Some(mix.all));
    }

    #[test]
    fn the_mix_saved_with_a_clip_is_used_when_it_changes_the_sound() {
        let titles = probe().source.audio_tracks;
        let stored = |volume| {
            let app = TrackMix {
                volume,
                ..FULL_VOLUME
            };
            Some(ClipMix {
                tracks: vec![FULL_VOLUME, app],
                full_mix_chosen: false,
            })
        };
        assert_eq!(stored_mix(None, &titles, None, true), None);
        assert_eq!(stored_mix(stored(1.0), &titles, None, true), None);
        let mix = stored_mix(stored(0.5), &titles, None, true).expect("mix");
        assert_eq!(mix.single.tracks, [1]);
        assert_eq!(mix.all.tracks, [0, 1]);
    }
}
