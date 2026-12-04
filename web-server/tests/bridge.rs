use futures_util::{SinkExt, StreamExt};
use rtl_sdr_protocol::{receive, send, Command, Event, Settings};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, http::HeaderValue, Message},
};

#[tokio::test]
#[ignore = "requires listening TCP sockets; run cargo test -p rtl-sdr-web --test bridge -- --ignored on an unrestricted host"]
async fn browser_commands_and_receiver_frames_cross_the_independent_gateway() {
    let backend = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = backend.local_addr().unwrap();
    let (gateway, bridge) = rtl_sdr_web::Gateway::start(address.to_string());
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web = http.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(http, rtl_sdr_web::app(gateway)).await.unwrap();
    });
    let task = tokio::spawn(async move {
        let (mut socket, _) = backend.accept().await.unwrap();
        send(
            &mut socket,
            &Event::Hello {
                version: 1,
                source: "test receiver".into(),
                gains: vec![],
                settings: Settings::default(),
                running: true,
            },
        )
        .await
        .unwrap();
        let command = receive::<_, Command>(&mut socket).await.unwrap();
        let Command::Configure { id, settings } = command else {
            panic!("expected configure")
        };
        assert_eq!(id, 7);
        assert_eq!(settings.tune_hz, 100_100_000);
        send(
            &mut socket,
            &Event::State {
                id,
                settings: settings.clone(),
            },
        )
        .await
        .unwrap();
        send(
            &mut socket,
            &Event::Frame {
                sequence: 1,
                settings,
                audio_rate: 48000,
                spectrum: vec![-42.; 2048],
                audio: vec![1234; 2400],
            },
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
    });
    let mut request = format!("ws://{web}/ws").into_client_request().unwrap();
    request.headers_mut().insert(
        "origin",
        HeaderValue::from_str(&format!("http://{web}")).unwrap(),
    );
    let (mut browser, _) = connect_async(request).await.unwrap();
    loop {
        let event = browser.next().await.unwrap().unwrap();
        if let Message::Text(json) = event {
            if serde_json::from_str::<Event>(&json).is_ok_and(|e| matches!(e, Event::Hello { .. }))
            {
                break;
            }
        }
    }
    let settings = Settings {
        tune_hz: 100_100_000,
        ..Settings::default()
    };
    browser
        .send(Message::Text(
            serde_json::to_string(&Command::Configure { id: 7, settings })
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(Ok(Message::Text(json))) = browser.next().await {
                if let Event::Frame {
                    audio, spectrum, ..
                } = serde_json::from_str::<Event>(&json).unwrap()
                {
                    assert_eq!(audio[0], 1234);
                    assert_eq!(spectrum.len(), 2048);
                    break;
                }
            }
        }
    })
    .await;
    assert!(event.is_ok());
    let mut bad = format!("ws://{web}/ws").into_client_request().unwrap();
    bad.headers_mut().insert(
        "origin",
        HeaderValue::from_static("https://hostile.example"),
    );
    assert!(connect_async(bad).await.is_err());
    task.await.unwrap();
    bridge.abort();
    server.abort();
}
