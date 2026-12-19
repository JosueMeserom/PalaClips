use palaclips_engine::events::TrackKind;
use palaclips_engine::library::AudioSelection;

use crate::clips::{ClipMix, TrackMix};

pub const FULL_VOLUME: TrackMix = TrackMix {
    volume: 1.0,
    mute: false,
    solo: false,
};

pub fn opening_mix(count: usize, stored: Option<ClipMix>) -> ClipMix {
    stored
        .filter(|stored| stored.tracks.len() == count)
        .unwrap_or_else(|| ClipMix {
            tracks: vec![FULL_VOLUME; count],
            full_mix_chosen: false,
        })
}

fn mutes_full_mix(kinds: &[TrackKind], state: &ClipMix, setting: bool) -> bool {
    setting
        && !state.full_mix_chosen
        && kinds
            .iter()
            .any(|kind| matches!(kind, TrackKind::Application | TrackKind::Game))
}

pub fn heard_mix(kinds: &[TrackKind], state: &ClipMix, setting: bool) -> Vec<TrackMix> {
    let muted = mutes_full_mix(kinds, state, setting);
    state
        .tracks
        .iter()
        .enumerate()
        .map(|(index, track)| TrackMix {
            mute: track.mute || (muted && kinds.get(index) == Some(&TrackKind::Mix)),
            ..*track
        })
        .collect()
}

pub fn change_track(
    kinds: &[TrackKind],
    state: &mut ClipMix,
    setting: bool,
    index: usize,
    next: TrackMix,
) {
    let heard = heard_mix(kinds, state, setting);
    let (Some(heard), Some(current)) = (heard.get(index), state.tracks.get_mut(index)) else {
        return;
    };
    let full_mix = kinds.get(index) == Some(&TrackKind::Mix);
    let chooses_full_mix = full_mix && next.mute != heard.mute;
    let mute = if full_mix && !chooses_full_mix {
        current.mute
    } else {
        next.mute
    };
    *current = TrackMix { mute, ..next };
    state.full_mix_chosen |= chooses_full_mix;
}

pub fn audible_tracks(mix: &[TrackMix]) -> Vec<bool> {
    let solo = mix.iter().any(|track| track.solo);
    mix.iter()
        .map(|track| !track.mute && track.volume > 0.0 && (!solo || track.solo))
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompressMix {
    pub single: AudioSelection,
    pub all: AudioSelection,
}

fn selection(mix: &[TrackMix]) -> AudioSelection {
    let (tracks, gains) = audible_tracks(mix)
        .into_iter()
        .zip(mix)
        .enumerate()
        .filter_map(|(index, (audible, track))| audible.then_some((index, track.volume)))
        .unzip();
    AudioSelection { tracks, gains }
}

pub fn compress_mix(kinds: &[TrackKind], state: &ClipMix, setting: bool) -> Option<CompressMix> {
    let untouched = state.tracks.iter().all(|track| *track == FULL_VOLUME);
    (!untouched).then(|| CompressMix {
        single: selection(&heard_mix(kinds, state, setting)),
        all: selection(&state.tracks),
    })
}

#[cfg(test)]
mod tests {
    use TrackKind::{Application, Game, Microphone, Mix};

    use super::*;

    const SEPARATE: [TrackKind; 4] = [Mix, Microphone, Game, Application];
    const MUTED: TrackMix = TrackMix {
        mute: true,
        ..FULL_VOLUME
    };

    fn mutes(mix: &[TrackMix]) -> Vec<bool> {
        mix.iter().map(|track| track.mute).collect()
    }

    fn opened() -> ClipMix {
        opening_mix(SEPARATE.len(), None)
    }

    fn opening_mutes(kinds: &[TrackKind], setting: bool) -> Vec<bool> {
        mutes(&heard_mix(kinds, &opening_mix(kinds.len(), None), setting))
    }

    fn changed(state: &ClipMix, setting: bool, index: usize, next: TrackMix) -> ClipMix {
        let mut state = state.clone();
        change_track(&SEPARATE, &mut state, setting, index, next);
        state
    }

    fn kept(tracks: &[usize], gains: &[f32]) -> AudioSelection {
        AudioSelection {
            tracks: tracks.into(),
            gains: gains.into(),
        }
    }

    #[test]
    fn the_full_mix_starts_muted_when_the_clip_has_separate_tracks() {
        assert_eq!(opening_mutes(&SEPARATE, true), [true, false, false, false]);
    }

    #[test]
    fn a_clip_with_only_the_mix_or_the_mix_and_mic_is_not_muted() {
        assert_eq!(opening_mutes(&[Mix], true), [false]);
        assert_eq!(opening_mutes(&[Mix, Microphone], true), [false, false]);
    }

    #[test]
    fn one_separate_app_or_game_is_enough_to_mute_the_full_mix() {
        assert_eq!(opening_mutes(&[Mix, Application], true), [true, false]);
        assert_eq!(opening_mutes(&[Mix, Game], true), [true, false]);
    }

    #[test]
    fn the_setting_off_plays_every_track() {
        assert_eq!(opening_mutes(&SEPARATE, false), [false; 4]);
    }

    #[test]
    fn turning_the_full_mix_back_on_sticks_for_the_clip() {
        let heard = heard_mix(&SEPARATE, &opened(), true)[0];
        let unmuted = TrackMix {
            mute: false,
            ..heard
        };
        let chosen = changed(&opened(), true, 0, unmuted);
        assert!(chosen.full_mix_chosen);
        let reopened = opening_mix(SEPARATE.len(), Some(chosen));
        assert!(!heard_mix(&SEPARATE, &reopened, true)[0].mute);
    }

    #[test]
    fn other_changes_keep_the_full_mix_muted_by_the_setting_only() {
        let quiet = TrackMix {
            volume: 0.5,
            ..FULL_VOLUME
        };
        let lowered = changed(
            &opened(),
            true,
            0,
            TrackMix {
                mute: true,
                ..quiet
            },
        );
        assert!(!lowered.full_mix_chosen);
        assert_eq!(lowered.tracks[0], quiet);
        let solo = TrackMix {
            solo: true,
            ..FULL_VOLUME
        };
        let soloed = changed(&lowered, true, 2, solo);
        assert_eq!(
            mutes(&heard_mix(&SEPARATE, &soloed, true)),
            [true, false, false, false]
        );
    }

    #[test]
    fn a_clip_reopens_with_its_saved_state_unless_its_tracks_changed() {
        let mut stored = ClipMix {
            full_mix_chosen: true,
            ..opened()
        };
        stored.tracks[1].volume = 0.3;
        assert_eq!(opening_mix(4, Some(stored.clone())), stored);
        stored.tracks.remove(0);
        assert!(!opening_mix(4, Some(stored)).full_mix_chosen);
    }

    #[test]
    fn the_export_keeps_track_one_when_only_the_setting_muted_it() {
        assert_eq!(audible_tracks(&opened().tracks), [true; 4]);
        let muted = changed(&opened(), false, 0, MUTED);
        assert_eq!(audible_tracks(&muted.tracks), [false, true, true, true]);
    }

    #[test]
    fn an_untouched_clip_is_compressed_with_track_one_alone() {
        assert_eq!(compress_mix(&SEPARATE, &opened(), true), None);
    }

    #[test]
    fn a_muted_app_stays_out_of_the_compressed_clip() {
        let muted = changed(&opened(), true, 3, MUTED);
        assert_eq!(
            compress_mix(&SEPARATE, &muted, true),
            Some(CompressMix {
                single: kept(&[1, 2], &[1.0, 1.0]),
                all: kept(&[0, 1, 2], &[1.0, 1.0, 1.0]),
            })
        );
    }

    #[test]
    fn a_soloed_track_is_compressed_alone_at_its_volume() {
        let solo = TrackMix {
            volume: 0.5,
            mute: false,
            solo: true,
        };
        let soloed = changed(&opened(), true, 2, solo);
        assert_eq!(
            compress_mix(&SEPARATE, &soloed, true),
            Some(CompressMix {
                single: kept(&[2], &[0.5]),
                all: kept(&[2], &[0.5]),
            })
        );
    }

    #[test]
    fn a_change_on_a_missing_track_is_ignored() {
        assert_eq!(changed(&opened(), true, 4, MUTED), opened());
    }
}
