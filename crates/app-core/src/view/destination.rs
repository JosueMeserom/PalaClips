#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Status,
    Gallery,
    Compress,
    Capture,
    Audio,
    Settings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipRequest {
    pub path: String,
    pub return_to: View,
    pub key: u64,
}

pub fn clip_request(
    clip: Option<&str>,
    from: View,
    previous: Option<&ClipRequest>,
) -> Option<ClipRequest> {
    clip.map(|path| ClipRequest {
        path: path.to_owned(),
        return_to: from,
        key: previous.map_or(0, |previous| previous.key) + 1,
    })
}

pub fn player_exit(request: Option<&ClipRequest>) -> View {
    request.map_or(View::Gallery, |request| request.return_to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_a_clip_from_status_returns_to_status() {
        let path = r"C:\clips\Fortnite\a.mp4";
        let request = clip_request(Some(path), View::Status, None);
        assert_eq!(
            request,
            Some(ClipRequest {
                path: path.into(),
                return_to: View::Status,
                key: 1,
            })
        );
        assert_eq!(player_exit(request.as_ref()), View::Status);
    }

    #[test]
    fn a_destination_without_a_clip_opens_no_player() {
        assert_eq!(clip_request(None, View::Status, None), None);
        assert_eq!(player_exit(None), View::Gallery);
    }

    #[test]
    fn opening_the_same_clip_again_is_a_new_request() {
        let first = clip_request(Some("a.mp4"), View::Status, None);
        let second = clip_request(Some("a.mp4"), View::Status, first.as_ref());
        assert_eq!(second.map(|request| request.key), Some(2));
    }
}
