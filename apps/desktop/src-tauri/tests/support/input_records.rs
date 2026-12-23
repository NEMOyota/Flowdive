//! Inspect the generated INPUT records only. Never touch physical devices.
use super::*;

fn keyboard(input: &INPUT) -> KEYBDINPUT {
    assert_eq!(input.r#type, INPUT_KEYBOARD);
    let k = unsafe { input.Anonymous.ki };
    assert_eq!(k.dwExtraInfo, tag());
    k
}
#[test]
fn unicode_preserves_utf16_order_without_virtual_keys() {
    for ch in ['小', '雨', ' ', '7', '🌦'] {
        let (events, cleanup) = unicode_events(ch);
        let units = ch.encode_utf16(&mut [0; 2]).to_vec();
        assert_eq!(events.len(), units.len() * 2);
        assert_eq!(cleanup.len(), units.len());
        for (idx, &unit) in units.iter().enumerate() {
            let down = keyboard(&events[idx * 2]);
            let up = keyboard(&events[idx * 2 + 1]);
            assert_eq!(down.wVk.0, 0);
            assert_eq!(up.wVk.0, 0);
            assert_eq!((down.wScan, up.wScan), (unit, unit));
            assert_eq!(down.dwFlags, KEYEVENTF_UNICODE);
            assert_eq!(up.dwFlags, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
            assert_eq!(keyboard(&cleanup[idx]).dwFlags, up.dwFlags);
        }
    }
}

#[test]
fn tab_chord_releases_in_reverse_order() {
    let (seq, cleanup) = chord_events(&[17, 84]);
    let keys = |batch: &[INPUT]| {
        batch
            .iter()
            .map(|e| {
                let k = keyboard(e);
                assert!(!k.dwFlags.contains(KEYEVENTF_UNICODE));
                (k.wVk.0, k.dwFlags.contains(KEYEVENTF_KEYUP))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        keys(&seq),
        [(17, false), (84, false), (84, true), (17, true)]
    );
    assert_eq!(keys(&cleanup), [(84, true), (17, true)]);
}
#[test]
fn one_click_is_one_pair_and_only_the_release_can_be_recovered() {
    for (kind, down, up, times) in [
        (Kind::Click, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 1),
        (
            Kind::DoubleClick,
            MOUSEEVENTF_LEFTDOWN,
            MOUSEEVENTF_LEFTUP,
            2,
        ),
        (
            Kind::RightClick,
            MOUSEEVENTF_RIGHTDOWN,
            MOUSEEVENTF_RIGHTUP,
            1,
        ),
    ] {
        let (events, cleanup) = click_events(kind).unwrap();
        let flags = |e: &INPUT| {
            assert_eq!(e.r#type, INPUT_MOUSE);
            let m = unsafe { e.Anonymous.mi };
            assert_eq!(m.dwExtraInfo, tag());
            m.dwFlags
        };
        assert_eq!(
            events.iter().map(flags).collect::<Vec<_>>(),
            [down, up].repeat(times)
        );
        assert_eq!(flags(&cleanup), up);
    }
    assert!(click_events(Kind::Move).is_err());
}
