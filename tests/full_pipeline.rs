//! The actual receiver and independent gateway, connected over an in-memory byte stream.
use rtl_sdr_protocol::{Command, Event, Mode, Settings};
use rtl_sdr_rust::receiver::{Receiver, Source};
use std::time::Duration;

#[tokio::test]
async fn receiver_to_gateway_streams_audio_and_accepts_browser_tuning() {
    let receiver =
        Receiver::start(Source::open("0", false, true).unwrap(), Settings::default()).unwrap();
    let (server, client) = tokio::io::duplex(2 << 20);
    let service = tokio::spawn(receiver.clone().serve_connection(server));
    let (gateway, bridge) = rtl_sdr_web::Gateway::from_stream(client);
    let mut browser = gateway.subscribe();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let json = browser.recv().await.unwrap();
            if matches!(
                serde_json::from_str::<Event>(&json).unwrap(),
                Event::Hello { .. }
            ) {
                break;
            }
        }
        let settings = Settings {
            mode: Mode::Am,
            bandwidth: 12000,
            ..Settings::default()
        };
        gateway
            .send_command(Command::Configure {
                id: 123,
                settings: settings.clone(),
            })
            .unwrap();
        let mut acknowledged = false;
        loop {
            let json = browser.recv().await.unwrap();
            match serde_json::from_str::<Event>(&json).unwrap() {
                Event::State { id: 123, .. } => acknowledged = true,
                Event::Frame {
                    settings: actual,
                    audio,
                    spectrum,
                    ..
                } if acknowledged => {
                    assert_eq!(actual, settings);
                    assert_eq!(spectrum.len(), 2048);
                    assert!(audio.iter().any(|&v| v.abs() > 1000));
                    break;
                }
                _ => {}
            }
        }
    })
    .await
    .expect("full pipeline timed out");
    receiver.shutdown();
    bridge.abort();
    service.abort();
}
