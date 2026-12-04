use rtl_sdr_protocol::{receive, send, Command, Event, Settings};
use rtl_sdr_rust::receiver::{Receiver, Source};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

#[tokio::test]
async fn receiver_streams_audio_and_fft_then_applies_tune_and_rejects_invalid_settings() {
    let receiver =
        Receiver::start(Source::open("0", false, true).unwrap(), Settings::default()).unwrap();
    let (mut socket, server) = tokio::io::duplex(1 << 20);
    let service = tokio::spawn(receiver.clone().serve_connection(server));
    assert!(matches!(
        receive::<_, Event>(&mut socket).await.unwrap(),
        Event::Hello { version: 1, .. }
    ));
    let frame = tokio::time::timeout(Duration::from_secs(3), receive::<_, Event>(&mut socket))
        .await
        .unwrap()
        .unwrap();
    match frame {
        Event::Frame {
            spectrum,
            audio,
            audio_rate,
            ..
        } => {
            assert_eq!(spectrum.len(), 2048);
            assert_eq!(audio_rate, 48000);
            assert!(!audio.is_empty());
            assert!(audio.iter().any(|&v| v.abs() > 200));
            assert!(spectrum.iter().all(|v| v.is_finite()));
        }
        other => panic!("expected frame, got {other:?}"),
    }
    let settings = Settings {
        tune_hz: 100_200_000,
        ..Settings::default()
    };
    send(
        &mut socket,
        &Command::Configure {
            id: 42,
            settings: settings.clone(),
        },
    )
    .await
    .unwrap();
    loop {
        if let Event::State {
            id,
            settings: state,
        } = receive::<_, Event>(&mut socket).await.unwrap()
        {
            assert_eq!(id, 42);
            assert_eq!(state, settings);
            break;
        }
    }
    let invalid = Settings {
        sample_rate: 400_000,
        ..settings.clone()
    };
    send(
        &mut socket,
        &Command::Configure {
            id: 43,
            settings: invalid,
        },
    )
    .await
    .unwrap();
    loop {
        if let Event::Error { id, .. } = receive::<_, Event>(&mut socket).await.unwrap() {
            assert_eq!(id, Some(43));
            break;
        }
    }
    send(&mut socket, &Command::Ping { id: 44 }).await.unwrap();
    loop {
        if let Event::Pong { id } = receive::<_, Event>(&mut socket).await.unwrap() {
            assert_eq!(id, 44);
            break;
        }
    }
    // Oversized frames are rejected before allocation and disconnect this client.
    socket
        .write_u32((rtl_sdr_protocol::MAX_MESSAGE + 1) as u32)
        .await
        .unwrap();
    let end = tokio::time::timeout(Duration::from_secs(2), async {
        while receive::<_, Event>(&mut socket).await.is_ok() {}
    })
    .await;
    assert!(end.is_ok());
    receiver.shutdown();
    service.abort();
}

#[tokio::test]
async fn stop_halts_frames_keeps_settings_and_start_resumes() {
    let receiver =
        Receiver::start(Source::open("0", false, true).unwrap(), Settings::default()).unwrap();
    let (mut socket, server) = tokio::io::duplex(1 << 20);
    let service = tokio::spawn(receiver.clone().serve_connection(server));
    assert!(matches!(
        receive::<_, Event>(&mut socket).await.unwrap(),
        Event::Hello { running: true, .. }
    ));
    send(
        &mut socket,
        &Command::SetRunning {
            id: 1,
            running: false,
        },
    )
    .await
    .unwrap();
    loop {
        if let Event::Running { id, running } = receive::<_, Event>(&mut socket).await.unwrap() {
            assert_eq!((id, running), (Some(1), false));
            break;
        }
    }
    let quiet = tokio::time::timeout(Duration::from_millis(400), async {
        loop {
            if let Event::Frame { .. } = receive::<_, Event>(&mut socket).await.unwrap() {
                break;
            }
        }
    })
    .await;
    assert!(quiet.is_err(), "frames continued after stop");
    let retuned = Settings {
        tune_hz: 99_800_000,
        ..Settings::default()
    };
    send(
        &mut socket,
        &Command::Configure {
            id: 2,
            settings: retuned.clone(),
        },
    )
    .await
    .unwrap();
    loop {
        if let Event::State { id, settings } = receive::<_, Event>(&mut socket).await.unwrap() {
            assert_eq!((id, settings), (2, retuned.clone()));
            break;
        }
    }
    let (mut late, late_server) = tokio::io::duplex(1 << 20);
    let late_service = tokio::spawn(receiver.clone().serve_connection(late_server));
    assert!(matches!(
        receive::<_, Event>(&mut late).await.unwrap(),
        Event::Hello { running: false, settings, .. } if settings == retuned
    ));
    send(
        &mut socket,
        &Command::SetRunning {
            id: 3,
            running: true,
        },
    )
    .await
    .unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Event::Frame { settings, .. } = receive::<_, Event>(&mut socket).await.unwrap() {
                break settings;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(frame.tune_hz, 99_800_000);
    service.abort();
    late_service.abort();
    receiver.shutdown();
}
