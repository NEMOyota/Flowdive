use flow_core::{
    audio::{Edge, Vad},
    echo::{Echo, N, Reference, Scene},
};
fn exercise(delay: usize, atten: f32, double: bool) -> (usize, usize, usize) {
    let mut aec = Echo::new().unwrap();
    let mut vad = Vad::default();
    let mut gate = flow_core::echo::NearEnd::default();
    let mut accepted = 0;
    let (mut starts, mut ends, mut first) = (0, 0, usize::MAX);
    let far = (0..N * 190)
        .map(|i| {
            let t = i as f32 / 16000.;
            let x = (t * (900. + 67. * (7. * t).sin())).sin() * 0.6
                + (t * 2411. + t * t * 403.).sin() * 0.28
                + (t * 6200.).sin() * 0.12;
            (x * 11000. * (0.65 + 0.35 * (12. * t).sin())) as i16
        })
        .collect::<Vec<_>>();
    for b in 0..170 {
        let mut r = [0; N];
        let mut c = [0; N];
        for j in 0..N {
            let i = b * N + j;
            if b < 115 {
                r[j] = far[i]
            }
            let echo = |d: usize| {
                if i >= d && i - d < 115 * N {
                    far[i - d] as f32
                } else {
                    0.
                }
            };
            let lag = delay + i / 10500;
            let t = i as f32 / 16000.;
            let near = if double && (64..92).contains(&b) {
                7100. * (t * 1375. + (13. * t).sin() * 2.).sin() + 2600. * (t * 3757.).sin()
            } else {
                0.
            };
            c[j] =
                (atten * (echo(lag) + 0.12 * echo(lag + 91)) + near + (i % 31) as f32 - 15.) as i16;
        }
        let clean = aec.process(&r, &c).unwrap();
        gate.feed(clean.info, &clean.samples);
        match vad.feed(&clean.samples) {
            Edge::Start => {
                gate.start(clean.info);
                starts += 1;
                first = first.min(b)
            }
            Edge::End(_) => {
                ends += 1;
                accepted += usize::from(gate.allow());
            }
            _ => {}
        }
    }
    assert_eq!(accepted, usize::from(double));
    (starts, ends, first)
}
#[test]
fn delayed_render_only_never_opens_vad() {
    for (delay, gain) in [(327, 0.1), (1140, 0.34), (2567, 0.68), (4012, 0.45)] {
        let (starts, ends, _) = exercise(delay, gain, false);
        println!(
            "delay {} samples, gain {gain}, starts {starts}, segments {ends}",
            delay
        );
        assert_eq!((starts, ends), (0, 0));
    }
}
#[test]
fn barge_in_while_playing() {
    for (delay, gain) in [(327, 0.1), (1140, 0.34), (2567, 0.68), (4012, 0.45)] {
        let (starts, ends, first) = exercise(delay, gain, true);
        println!(
            "double talk {delay} samples, gain {gain}, starts {starts}, segments {ends}, onset {} ms",
            first.saturating_sub(63) * 20
        );
        assert_eq!((starts, ends), (1, 1));
        assert!((64..=68).contains(&first));
    }
}
#[test]
fn scene_and_fifo() {
    assert_eq!(Scene::Auto.resolve("耳机"), Scene::Headset);
    assert_eq!(Scene::Auto.resolve("USB DAC"), Scene::Speaker);
    let mut f = Reference::default();
    for _ in 0..100 {
        for _ in 0..321 {
            f.push(5)
        }
        f.take();
    }
    for _ in 0..9 {
        f.take();
    }
    assert_eq!(f.take(), [0; N]);
}

#[test]
fn residual_burst_cannot_be_submitted_to_asr() {
    use flow_core::echo::{Diagnostics, NearEnd};
    let mut gate = NearEnd::default();
    let d = Diagnostics {
        aec: true,
        reference: true,
        delay_ms: 200,
        double_talk: true,
        ..Default::default()
    };
    gate.start(d);
    for _ in 0..12 {
        gate.feed(d, &[5000; N]);
    }
    assert!(!gate.allow());
    for _ in 0..20 {
        gate.feed(d, &[0; N]);
    }
    assert!(!gate.allow());
    for _ in 0..3 {
        gate.feed(d, &[1200; N]);
    }
    assert!(gate.allow());
    gate.start(Diagnostics::default());
    assert!(gate.allow());
}

#[test]
fn reference_fifo_bursts_and_tail() {
    let mut reference = Reference::default();
    let mut aec = Echo::new().unwrap();
    let mut vad = Vad::default();
    let far = |n: usize| -> i16 {
        if (n / 320) % 37 > 24 || n >= 155 * 320 {
            return 0;
        }
        let t = n as f32 / 16000.;
        (11800. * ((1200. + t * 67.) * t).sin() + 4000. * (1705. * t).sin()) as i16
    };
    for b in 0..180 {
        let mut mic = [0; N];
        for (j, x) in mic.iter_mut().enumerate() {
            let i = b * N + j;
            reference.push(far(i));
            *x = if i < 2140 {
                0
            } else {
                far(i - 2140) / 3 + far(i - 2112) / 14
            };
        }
        let block = aec.process(&reference.take(), &mic).unwrap();
        assert!(
            matches!(vad.feed(&block.samples), Edge::None),
            "unexpected edge at {b}"
        );
    }
}
