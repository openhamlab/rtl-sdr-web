use rtl_sdr_protocol::{receive, Event, Settings};
use rtl_sdr_rust::receiver::{Receiver, Source};
use tokio::net::{TcpListener, TcpStream};

#[tokio::test]
#[ignore = "requires listening TCP sockets; run cargo test --test loopback -- --ignored on an unrestricted host"]
async fn receiver_tcp_listener_accepts_real_client() {
    let receiver =
        Receiver::start(Source::open("0", false, true).unwrap(), Settings::default()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let service = tokio::spawn(receiver.clone().serve(listener));
    let mut client = TcpStream::connect(address).await.unwrap();
    assert!(matches!(
        receive::<_, Event>(&mut client).await.unwrap(),
        Event::Hello { version: 1, .. }
    ));
    receiver.shutdown();
    service.abort();
}
