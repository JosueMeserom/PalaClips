use std::path::PathBuf;

use crate::AppCore;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    Malformed,
    Unknown,
}

impl AppCore {
    pub fn served_file(&self, uri_path: &str) -> Result<PathBuf, Refused> {
        let path = percent_decode(uri_path.trim_start_matches('/'))
            .map(PathBuf::from)
            .ok_or(Refused::Malformed)?;
        if self.may_serve(&path) {
            Ok(path)
        } else {
            Err(Refused::Unknown)
        }
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestApp, write_clip};

    fn encoded(path: &std::path::Path) -> String {
        let bytes = path.to_str().expect("path").bytes();
        bytes.fold("/".to_owned(), |text, byte| format!("{text}%{byte:02X}"))
    }

    #[test]
    fn only_the_clips_of_the_library_are_served() {
        let app = TestApp::new("served");
        let clip = app.clip("served");
        let stranger = app.dir.join("stranger.mp4");
        write_clip(&stranger);
        app.core.open_library().expect("library");
        assert_eq!(app.core.served_file(&encoded(&clip)), Ok(clip.clone()));
        let climbing = clip.with_file_name("..").join("..").join("stranger.mp4");
        for refused in [&stranger, &climbing] {
            let served = app.core.served_file(&encoded(refused));
            assert_eq!(served, Err(Refused::Unknown));
        }
        assert_eq!(app.core.served_file("/%ZZ"), Err(Refused::Malformed));
    }

    #[test]
    fn encoded_windows_paths_are_decoded() {
        assert_eq!(
            percent_decode("C%3A%5CVid%C3%A9os%5CPalaClips%5Cclip%20un.mp4").as_deref(),
            Some("C:\\Vidéos\\PalaClips\\clip un.mp4")
        );
        assert_eq!(percent_decode("%ZZ"), None);
    }
}
