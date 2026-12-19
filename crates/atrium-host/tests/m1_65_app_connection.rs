//! M1-65: what `verify_app_connection` and `VerifiedApp::still_holds` say
//! about the honest app, here this test itself. The strangers are in
//! `atrium-daemon/tests/m1_65_app_peer_holder.rs`.

use atrium_host::peer::{current_app_identity, verify_app_connection};
use tokio::io::AsyncWriteExt;
use tokio::net::UnixStream;

#[tokio::test]
async fn the_app_holds_its_connection_message_after_message() {
    let me = current_app_identity().expect("this test's identity");
    let (mut app, daemon) = UnixStream::pair().expect("a connection");
    let verified = verify_app_connection(&daemon, &me).expect("the app");
    assert_eq!(verified.peer.pid, std::process::id());
    for _ in 0..3 {
        app.write_all(b"a message").await.expect("sends");
        verified.still_holds(&daemon).expect("the app still");
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn nothing_may_wait_before_the_welcome() {
    use atrium_host::peer::PeerError;

    let me = current_app_identity().expect("this test's identity");
    let (mut app, daemon) = UnixStream::pair().expect("a connection");
    app.write_all(b"x").await.expect("sends");
    let refused = verify_app_connection(&daemon, &me);
    assert!(matches!(refused, Err(PeerError::NotApp(_))), "{refused:?}");
}

/// An app that left can't be named, so its last message isn't acted on.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn an_app_that_closed_the_connection_no_longer_holds_it() {
    let me = current_app_identity().expect("this test's identity");
    let (mut app, daemon) = UnixStream::pair().expect("a connection");
    let verified = verify_app_connection(&daemon, &me).expect("the app");
    app.write_all(b"a last message").await.expect("sends");
    drop(app);
    assert!(verified.still_holds(&daemon).is_err());
    assert!(verify_app_connection(&daemon, &me).is_err());
}
