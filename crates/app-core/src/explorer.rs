use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use palaclips_engine::events::Localized;

pub fn open(path: &Path) -> Result<(), Localized> {
    launch(Command::new("explorer").arg(path))
}

pub fn reveal(path: &Path) -> Result<(), Localized> {
    use std::os::windows::process::CommandExt;
    // Command::arg quotes the whole "/select,..." when the path has spaces, and Explorer then ignores it: https://github.com/rust-lang/rust/issues/29494
    launch(Command::new("explorer").raw_arg(select_argument(path)))
}

fn launch(command: &mut Command) -> Result<(), Localized> {
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| Localized::new("explorer_failed").with("detail", error.to_string()))
}

fn select_argument(path: &Path) -> OsString {
    let mut select = OsString::from("/select,\"");
    select.push(path.as_os_str());
    select.push("\"");
    select
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_quotes_only_the_path_after_select() {
        let path = Path::new(r"D:\My Videos\Vidéos\PalaClips\Rocket League\clip.mp4");
        assert_eq!(
            select_argument(path),
            OsString::from(r#"/select,"D:\My Videos\Vidéos\PalaClips\Rocket League\clip.mp4""#)
        );
    }
}
