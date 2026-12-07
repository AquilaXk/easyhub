//! The runtime against a scripted relay on loopback, which takes every leg the desktop dials at once (its own, and the one-shot
//! legs of the registrations it revokes) and names each by the device it authenticated as.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use base64::Engine;
use easyhub_core_api::state::{SectionChange, StatePublisher};
use easyhub_protocol::SectionName;
use futures::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};

use super::*;
use crate::bridge::{DialError, UpEvent, Upstream};
use crate::e2ee::{Challenge, Channel, ClientHandshakeOptions, E2eeError, PairingMaterial, Wire, create_client_handshake, generate_claim_key_pair};
use crate::section::RemoteSectionValue;

const CRED: &str = "0123456789abcdef0123456789abcdef";

struct Silent;
impl StatePublisher for Silent {
    fn publish(&self, _: SectionName, _: Option<String>, _: SectionChange) {}
}

struct Quiet;
impl RemoteEvents for Quiet {
    fn controller_key_delivered(&self, _: &str) {}
    fn owed_access_changed(&self) {}
    fn status(&self, _: Value) {}
}

struct NoEffects;
impl PairCodeEffects for NoEffects {
    fn send(&mut self, _: Value) -> bool {
        false
    }
    fn publish(&mut self, _: Option<&PairCodeView>) {}
    fn wake_at(&mut self, _: u64) {}
}

/// A core that takes every bridged socket and says nothing on it.
struct IdleCore;
struct Idle;

#[async_trait]
impl Upstream for Idle {
    async fn send(&mut self, _: Frame) -> Result<(), DialError> {
        Ok(())
    }
    async fn recv(&mut self) -> Option<UpEvent> {
        std::future::pending().await
    }
    async fn close(&mut self, _: u16) {}
}

#[async_trait]
impl Dialer for IdleCore {
    async fn dial(&self, _: &str) -> Result<Box<dyn Upstream>, DialError> {
        Ok(Box::new(Idle))
    }
}

/// A frame the desktop sent, with the device its leg authenticated as.
type Seen = (String, Value);
type Legs = Arc<Mutex<HashMap<String, mpsc::UnboundedSender<Value>>>>;

/// The device id of a leg's Basic credential.
fn device_of(request: &Request) -> String {
    let credential = request.headers().get("authorization").and_then(|value| value.to_str().ok()).and_then(|value| value.strip_prefix("Basic "));
    let decoded = credential.and_then(|text| base64::engine::general_purpose::STANDARD.decode(text).ok()).unwrap_or_default();
    String::from_utf8_lossy(&decoded).split(':').next().unwrap_or_default().to_owned()
}

/// What the relay answers itself: the listing of `clients`, `revoke_ok` to an unpair, and every device revocation confirmed.
fn answer(frame: &Value, revoke_ok: bool, clients: &Value) -> Option<Value> {
    match frame["type"].as_str()? {
        "list-clients" => Some(json!({ "type": "clients-list", "requestId": frame["requestId"], "clients": clients })),
        "revoke-client" => Some(json!({ "type": "client-revoked", "requestId": frame["requestId"], "ok": revoke_ok })),
        "revoke-device" => Some(json!({ "type": "device-revoked", "ok": true })),
        _ => None,
    }
}

/// One leg: the capabilities, without the `binaryFrames` a relay may withhold (`ice`: with TURN issuance, whose requests it never
/// answers), then the relay's answers and the test's frames.
async fn serve(
    stream: tokio::net::TcpStream,
    revoke_ok: bool,
    ice: bool,
    clients: Value,
    seen: mpsc::UnboundedSender<Seen>,
    legs: Legs,
    stalls: Arc<AtomicUsize>,
) {
    let named = Arc::new(Mutex::new(String::new()));
    let name = named.clone();
    let callback = move |request: &Request, response: Response| {
        *lock(&name) = device_of(request);
        Ok::<_, ErrorResponse>(response)
    };
    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(stream, callback).await else { return };
    let device = lock(&named).clone();
    let (to_leg, mut outbox) = mpsc::unbounded_channel::<Value>();
    lock(&legs).insert(device.clone(), to_leg);
    let mut caps = json!({ "type": "relay-capabilities", "textFrames": 1, "maxFrameBytes": 1_048_576 });
    if ice {
        caps["ice"] = json!(1);
    }
    if ws.send(Message::Text(caps.to_string().into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            // `biased`: what the test queued goes out before the answer to a request read in the same wake.
            biased;
            frame = outbox.recv() => {
                let Some(frame) = frame else { return };
                if ws.send(Message::Text(frame.to_string().into())).await.is_err() {
                    return;
                }
            }
            message = ws.next() => {
                let Some(Ok(message)) = message else { return };
                let Message::Text(text) = message else { continue };
                let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) else { continue };
                let stalled = frame["type"] == "revoke-device" && stalls.try_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1)).is_ok();
                if !stalled
                    && let Some(reply) = answer(&frame, revoke_ok, &clients)
                    && ws.send(Message::Text(reply.to_string().into())).await.is_err()
                {
                    return;
                }
                let _ = seen.send((device.clone(), frame));
            }
        }
    }
}

struct Relay {
    port: u16,
    seen: mpsc::UnboundedReceiver<Seen>,
    backlog: Vec<Seen>,
    /// The writer of each device's latest leg.
    legs: Legs,
    /// Device revocations still to read and leave unanswered, their legs held open and silent.
    stalls: Arc<AtomicUsize>,
}

impl Relay {
    async fn start(revoke_ok: bool) -> Self {
        Self::listing(revoke_ok, &[]).await
    }

    /// A relay that lists the paired devices `clients`.
    async fn listing(revoke_ok: bool, clients: &[&str]) -> Self {
        Self::serving(revoke_ok, false, clients).await
    }

    /// A relay that says it issues TURN credentials and never answers an `ice-servers-request`.
    async fn withholding_ice() -> Self {
        Self::serving(true, true, &[]).await
    }

    async fn serving(revoke_ok: bool, ice: bool, clients: &[&str]) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (seen_tx, seen) = mpsc::unbounded_channel();
        let legs = Legs::default();
        let held = legs.clone();
        let stalls = Arc::new(AtomicUsize::new(0));
        let left = stalls.clone();
        let clients: Value = clients.iter().map(|id| json!({ "id": id })).collect();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, revoke_ok, ice, clients.clone(), seen_tx.clone(), held.clone(), left.clone()));
            }
        });
        Self { port, seen, backlog: Vec::new(), legs, stalls }
    }

    /// The next `count` device revocations are read and never answered: each exchange stalls past its upgrade.
    fn stall_revocations(&self, count: usize) {
        self.stalls.store(count, Ordering::SeqCst);
    }

    /// Ends the latest leg of `device` with no close frame, as a lost network path does.
    fn lose(&self, device: &str) {
        lock(&self.legs).remove(device);
    }

    /// The first frame, kept or still to come, that `wanted` accepts; the others stay for later asks.
    async fn frame(&mut self, wanted: impl Fn(&str, &Value) -> bool) -> Seen {
        if let Some(at) = self.backlog.iter().position(|(device, frame)| wanted(device, frame)) {
            return self.backlog.remove(at);
        }
        loop {
            let seen = self.seen.recv().await.expect("the relay ended");
            if wanted(&seen.0, &seen.1) {
                return seen;
            }
            self.backlog.push(seen);
        }
    }

    /// Every frame that arrived so far and `wanted` accepts, without waiting for more.
    fn arrived(&mut self, wanted: impl Fn(&str, &Value) -> bool) -> Vec<Value> {
        while let Ok(seen) = self.seen.try_recv() {
            self.backlog.push(seen);
        }
        self.backlog.iter().filter(|(device, frame)| wanted(device, frame)).map(|(_, frame)| frame.clone()).collect()
    }

    /// The device of the desktop's leg, once it announced its pairing token (the last of what a leg sends on open).
    async fn leg(&mut self) -> String {
        self.frame(|_, frame| frame["type"] == "set-client-token").await.0
    }

    /// Writes `frame` to the latest leg of `device`.
    fn send(&self, device: &str, frame: Value) {
        lock(&self.legs)[device].send(frame).unwrap();
    }

    /// What the desktop sent client `id` next: a frame's data, or the reason it closed the client.
    async fn to_client(&mut self, id: &str) -> Result<String, String> {
        let (_, frame) = self.frame(|_, frame| matches!(frame["type"].as_str(), Some("frame" | "close-client")) && frame["clientId"] == id).await;
        let text = |name: &str| frame[name].as_str().unwrap_or_default().to_owned();
        if frame["type"] == "close-client" { Err(text("reason")) } else { Ok(text("data")) }
    }

    /// The phone `id` of `credential` opens and completes its handshake.
    async fn pair(&mut self, device: &str, pairing: &PairingMaterial, id: &str, credential: &str) -> Channel {
        self.send(device, json!({ "type": "client-open", "clientId": id, "browserClientId": credential }));
        let challenge = Challenge::parse(serde_json::from_str(&self.to_client(id).await.unwrap()).unwrap()).unwrap();
        let (hello, mut channel) = create_client_handshake(pairing, &challenge, ClientHandshakeOptions::default()).unwrap();
        self.send(device, json!({ "type": "frame", "clientId": id, "data": hello.to_string() }));
        let ready: Value = serde_json::from_slice(&channel.open(Wire::Text(&self.to_client(id).await.unwrap())).unwrap()).unwrap();
        assert_eq!(ready["type"], "e2ee-ready");
        channel
    }
}

/// A runtime over the remote-access files in `dir`, switched on against the relay at `port`.
async fn runtime(dir: &std::path::Path, port: u16) -> RemoteRuntime {
    let cfg = RuntimeConfig {
        dir: dir.to_path_buf(),
        relay_url: Some(format!("ws://127.0.0.1:{port}")),
        app_version: None,
        durability: easyhub_rt::testing::tokens().durability_io,
        dialer: Arc::new(IdleCore),
        registry: Arc::new(DeviceRegistry::default()),
        section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
        settings: Arc::new(AccessSettings::new(dir.to_path_buf(), Arc::new(|| "PC".to_owned()))),
        link: LegLink::default(),
        events: Arc::new(Quiet),
    };
    let runtime = RemoteRuntime::new(cfg, Box::new(|_| Box::new(NoEffects)));
    runtime.prepare().await.unwrap();
    runtime.start(true).await.unwrap();
    runtime
}

/// A rotation's replaced registration is deleted at the relay on a leg authenticated as itself, and leaves the queue once the
/// relay confirmed it; the live registration is not asked to delete itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_rotation_revokes_the_replaced_registration_at_the_relay() {
    let dir = tempfile::tempdir().unwrap();
    let mut relay = Relay::start(true).await;
    let runtime = runtime(dir.path(), relay.port).await;
    let replaced = relay.leg().await;
    runtime.rotate().await.unwrap();
    // Nothing but the drain sends `revoke-device`: the bound makes a revocation that never comes a failure, not a hang.
    let revoked = easyhub_rt::time::timeout(Duration::from_secs(30), relay.frame(|_, frame| frame["type"] == "revoke-device")).await;
    let (device, _) = revoked.expect("the replaced registration was never revoked");
    assert_eq!(device, replaced);
    assert_ne!(runtime.host_id(), replaced, "the live registration is another");
    // The drain holds its permit until the confirmed identity has left the queue.
    drop(runtime.inner.device_drain.acquire().await.unwrap());
    let path = dir.path().to_path_buf();
    let queued = runtime.inner.durable(move |lane| DeviceFiles::new(path).load_queue(lane)).await.unwrap().unwrap();
    assert!(queued.is_empty(), "the confirmed revocation left the queue");
    runtime.close().await;
}

/// A revocation the relay leaves unanswered after the upgrade holds the drain no longer than the connection it started on: once
/// that leg is lost and opened again, the replaced registration is revoked on the new connection and leaves the queue.
#[tokio::test(flavor = "multi_thread")]
async fn a_revocation_stalled_on_a_lost_connection_is_made_on_the_next() {
    let bound = Duration::from_secs(30);
    let revocation = |_: &str, frame: &Value| frame["type"] == "revoke-device";
    let dir = tempfile::tempdir().unwrap();
    let mut relay = Relay::start(true).await;
    relay.stall_revocations(1);
    let runtime = runtime(dir.path(), relay.port).await;
    let replaced = relay.leg().await;
    runtime.rotate().await.unwrap();
    let live = relay.leg().await;
    let (device, _) = easyhub_rt::time::timeout(bound, relay.frame(revocation)).await.expect("the replaced registration was never asked");
    assert_eq!(device, replaced, "the stalled exchange is the replaced registration's");
    relay.lose(&live);
    let reopened = easyhub_rt::time::timeout(bound, relay.leg()).await.expect("the leg was never opened again");
    assert_eq!(reopened, live);
    let (device, _) = easyhub_rt::time::timeout(bound, relay.frame(revocation)).await.expect("the pending revocation waited on the lost connection");
    assert_eq!(device, replaced);
    // The relay confirmed this one; the drain holds its permit until the identity has left the queue.
    drop(runtime.inner.device_drain.acquire().await.unwrap());
    let path = dir.path().to_path_buf();
    let queued = runtime.inner.durable(move |lane| DeviceFiles::new(path).load_queue(lane)).await.unwrap().unwrap();
    assert!(queued.is_empty(), "the revocation acknowledged on the new connection left the queue");
    runtime.close().await;
}

/// An unpair the relay refuses still ends the device's access: its live client is closed before the relay is asked, with the
/// reason phones read as a lost pairing, and its next connection is refused at the open.
#[tokio::test(flavor = "multi_thread")]
async fn an_unpaired_device_is_closed_now_and_refused_at_a_later_open_whatever_the_relay_did() {
    let dir = tempfile::tempdir().unwrap();
    let mut relay = Relay::start(false).await;
    let runtime = runtime(dir.path(), relay.port).await;
    let device = relay.leg().await;
    let pairing = runtime.inner.live().unwrap().identity.pairing();
    let _phone = relay.pair(&device, &pairing, "p1", CRED).await;

    assert!(runtime.revoke_client(CRED).await.is_err(), "the relay refused the unpair");
    relay.frame(|_, frame| frame["type"] == "revoke-client").await;
    let closed = relay.arrived(|_, frame| frame["type"] == "close-client" && frame["clientId"] == "p1");
    assert_eq!(closed, vec![json!({ "type": "close-client", "clientId": "p1", "reason": UNPAIRED_CLOSE })]);

    relay.send(&device, json!({ "type": "client-open", "clientId": "p2", "browserClientId": CRED }));
    assert_eq!(relay.to_client("p2").await, Err(UNPAIRED_CLOSE.to_owned()), "refused, not challenged");
    runtime.close().await;
}

/// A relay that withholds `binaryFrames` and strips the transport offer and `deflate` from the challenge in transit is caught: the
/// phone's transcript check sees the challenge it was given is not the one offered.
#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_withholds_binary_frames_cannot_alter_the_handshake_unseen() {
    let dir = tempfile::tempdir().unwrap();
    let mut relay = Relay::start(true).await;
    let runtime = runtime(dir.path(), relay.port).await;
    let device = relay.leg().await;
    let pairing = runtime.inner.live().unwrap().identity.pairing();
    relay.send(&device, json!({ "type": "client-open", "clientId": "p1", "browserClientId": CRED }));
    let mut offered: Value = serde_json::from_str(&relay.to_client("p1").await.unwrap()).unwrap();
    let members = offered.as_object_mut().unwrap();
    members.shift_remove("transportWebrtc");
    members.shift_remove("deflate");
    let challenge = Challenge::parse(offered).unwrap();
    let (hello, mut phone) = create_client_handshake(&pairing, &challenge, ClientHandshakeOptions { transport: true, ..Default::default() }).unwrap();
    relay.send(&device, json!({ "type": "frame", "clientId": "p1", "data": hello.to_string() }));
    let ready: Value = serde_json::from_slice(&phone.open(Wire::Text(&relay.to_client("p1").await.unwrap())).unwrap()).unwrap();
    assert_eq!(phone.confirm_handshake(&ready), Err(E2eeError::TranscriptMismatch));
    runtime.close().await;
}

/// The ICE set a relay has not answered for is not in hand, before the request and while it waits: the session the phone opens then
/// sends its records (`e2ee-ready` first) at once instead of holding them for an offer that needs the relay's answer.
#[tokio::test(flavor = "multi_thread")]
async fn an_ice_set_the_relay_has_not_answered_is_not_in_hand() {
    let dir = tempfile::tempdir().unwrap();
    let mut relay = Relay::withholding_ice().await;
    let runtime = runtime(dir.path(), relay.port).await;
    let device = relay.leg().await;
    assert_eq!(runtime.ice_in_hand(), None, "nothing was issued yet");
    // The open fetches the set while the phone answers the challenge; the relay reads the request and never answers it.
    relay.send(&device, json!({ "type": "client-open", "clientId": "p1", "browserClientId": CRED }));
    // The bound makes a request that never comes a failure, not a hang.
    let asked = easyhub_rt::time::timeout(Duration::from_secs(30), relay.frame(|_, frame| frame["type"] == "ice-servers-request")).await;
    asked.expect("the open never asked for the ICE set");
    assert_eq!(runtime.ice_in_hand(), None, "a request still waiting for the relay put the set in hand");
    runtime.close().await;
}

/// A device's push subscription is filed under its own credential whatever `clientId` it names; another credential naming its
/// endpoint with other keys is refused, and neither a registration nor a removal touches another device's row.
#[tokio::test(flavor = "multi_thread")]
async fn a_push_subscription_belongs_to_the_credential_that_registered_it() {
    let dir = tempfile::tempdir().unwrap();
    let relay = Relay::start(true).await;
    let runtime = runtime(dir.path(), relay.port).await;
    let keys = generate_claim_key_pair().public_key;
    let subscription =
        |p256dh: &str| json!({ "endpoint": "https://push.example/b", "p256dh": p256dh, "auth": "AAAAAAAAAAAAAAAAAAAAAA", "clientId": "device-b" });
    runtime.register_push_subscription("device-b", &subscription(&keys)).await.unwrap();
    assert!(!runtime.remove_push_subscription("device-a", &json!("https://push.example/b")).await.unwrap(), "B's row is not A's to remove");
    // Device A names B, and B's endpoint, with keys of its own: B's browser would no longer read what is sent to it.
    let refused = runtime.register_push_subscription("device-a", &subscription(&generate_claim_key_pair().public_key)).await.unwrap_err();
    assert!(matches!(&refused, RemoteError::Invalid(message) if message == "This push endpoint is registered with other keys."), "{refused:?}");
    // With B's own keys it is B's browser, paired again.
    runtime.register_push_subscription("device-a", &subscription(&keys)).await.unwrap();
    let path = dir.path().to_path_buf();
    let rows = runtime.inner.durable(move |lane| crate::push::legacy::LegacyPushStore::new(&path).list(lane)).await.unwrap().unwrap();
    let owners: Vec<_> = rows.iter().map(|row| (row.client_id.as_str(), row.endpoint.as_str())).collect();
    assert_eq!(owners, [("device-b", "https://push.example/b"), ("device-a", "https://push.example/b")]);
    assert!(runtime.remove_push_subscription("device-a", &json!("https://push.example/b")).await.unwrap());
    let path = dir.path().to_path_buf();
    let rows = runtime.inner.durable(move |lane| crate::push::legacy::LegacyPushStore::new(&path).list(lane)).await.unwrap().unwrap();
    assert_eq!(rows.iter().map(|row| row.client_id.as_str()).collect::<Vec<_>>(), ["device-b"], "only A's own row went");
    runtime.close().await;
}

/// Whether a notification for `device` was posted to its browser at `push.invalid`, a name that never resolves: a post is one the
/// push service refused, and a delivery that posts nothing finds the device without notifications.
async fn posted(runtime: &RemoteRuntime, device: &str) -> bool {
    let push = PushDelivery {
        device_id: device.into(),
        session_id: "session-1".into(),
        title: "Title".into(),
        body: "Done.".into(),
        reason: Reason::TurnFinished,
        host_id: String::new(),
        approval: None,
    };
    match runtime.deliver_push(&push).await {
        Err(sentence) if sentence.starts_with("The push service refused it (") => true,
        Err(sentence) if sentence == PUSH_NOT_ALLOWED => false,
        other => panic!("{other:?}"),
    }
}

/// A browser paired again while its old pairing is still listed holds its one endpoint under both: a notification both devices
/// hear is posted to it once, through the newer pairing, and after an unpair of either it is still posted to through the other.
#[tokio::test(flavor = "multi_thread")]
async fn a_browser_paired_twice_is_posted_to_once_and_stays_subscribed_through_either_unpair() {
    const OLD: &str = "1111111111111111aaaaaaaaaaaaaaaa";
    const NEW: &str = "2222222222222222bbbbbbbbbbbbbbbb";
    let browser = json!({ "endpoint": "https://push.invalid/browser", "p256dh": generate_claim_key_pair().public_key, "auth": "AAAAAAAAAAAAAAAAAAAAAA" });
    for (unpaired, kept) in [(OLD, NEW), (NEW, OLD)] {
        let dir = tempfile::tempdir().unwrap();
        // The relay refuses the unpair, so the unpaired device's row stays and only its pairing ends.
        let mut relay = Relay::listing(false, &[OLD, NEW]).await;
        let runtime = runtime(dir.path(), relay.port).await;
        relay.leg().await;
        runtime.list_clients().await.unwrap();
        for credential in [OLD, NEW] {
            runtime.register_push_subscription(credential, &browser).await.unwrap();
        }
        assert_eq!((posted(&runtime, OLD).await, posted(&runtime, NEW).await), (false, true), "one post, through the newer pairing");
        assert!(runtime.revoke_client(unpaired).await.is_err(), "the relay refused the unpair");
        assert!(posted(&runtime, kept).await, "posted through {kept} once {unpaired} was unpaired");
        runtime.close().await;
    }
}

/// A pairing prompt ends with the leg it came on: once remote access is switched off it is gone from the state and cannot be
/// approved, since no leg could carry the answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_pairing_prompt_ends_with_its_leg() {
    let dir = tempfile::tempdir().unwrap();
    let mut relay = Relay::start(true).await;
    let runtime = runtime(dir.path(), relay.port).await;
    let device = relay.leg().await;
    let claim = json!({
        "type": "client-claim", "claimId": "claim-1", "clientId": "browser-1",
        "publicKey": generate_claim_key_pair().public_key, "expiresAt": now_ms() + 60_000,
    });
    relay.send(&device, claim);
    // The relay wrote the claim before its answer to this listing, and the leg is read in order.
    runtime.list_clients().await.unwrap();
    assert_eq!(runtime.section_value().claims.len(), 1, "the prompt is shown");
    runtime.stop().await.unwrap();
    assert!(runtime.section_value().claims.is_empty(), "the prompt went with its leg");
    assert!(!runtime.resolve_claim("claim-1", true).await.unwrap(), "no prompt is left to approve");
    runtime.close().await;
}

#[tokio::test]
async fn handshake_timeout_defaults_to_ten_seconds_and_can_be_overridden() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = || RuntimeConfig {
        dir: dir.path().to_path_buf(),
        relay_url: None,
        app_version: None,
        durability: easyhub_rt::testing::tokens().durability_io,
        dialer: Arc::new(IdleCore),
        registry: Arc::new(DeviceRegistry::default()),
        section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
        settings: Arc::new(AccessSettings::new(dir.path().to_path_buf(), Arc::new(|| "PC".to_owned()))),
        link: LegLink::default(),
        events: Arc::new(Quiet),
    };
    let default = RemoteRuntime::new(cfg(), Box::new(|_| Box::new(NoEffects)));
    assert_eq!(default.inner.state().handshake_timeout, Duration::from_secs(10));
    let custom = RemoteRuntime::new(cfg(), Box::new(|_| Box::new(NoEffects))).with_handshake_timeout(Duration::from_millis(250));
    assert_eq!(custom.inner.state().handshake_timeout, Duration::from_millis(250));
}

#[tokio::test]
async fn a_pairing_view_without_a_configured_relay_is_refused_with_the_clear_message() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = RemoteRuntime::new(
        RuntimeConfig {
            dir: dir.path().to_path_buf(),
            relay_url: None,
            app_version: None,
            durability: easyhub_rt::testing::tokens().durability_io,
            dialer: Arc::new(IdleCore),
            registry: Arc::new(DeviceRegistry::default()),
            section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
            settings: Arc::new(AccessSettings::new(dir.path().to_path_buf(), Arc::new(|| "PC".to_owned()))),
            link: LegLink::default(),
            events: Arc::new(Quiet),
        },
        Box::new(|_| Box::new(NoEffects)),
    );
    let owner = crate::pair_code::PairOwner { id: 1, alive: tokio_util::sync::CancellationToken::new() };
    let refused = runtime.pair_code("ensure", Some(owner)).await.unwrap_err();
    assert_eq!(refused.to_string(), crate::leg::NO_RELAY_MESSAGE);
    assert!(refused.to_string().contains("EASYHUB_RELAY_URL") && refused.to_string().contains("no default"), "{refused}");
}

/// If a leg is cancelled (by `stop()`, `suspend()`, or `rotate()`) while `on_open` is awaiting the
/// durability-lane settings read, `on_open` must not resurrect `connected`, flip `link_up`, or send
/// stale open envelopes onto the link.
#[tokio::test(flavor = "multi_thread")]
async fn cancelled_leg_on_open_does_not_resurrect_connected_state() {
    let dir = tempfile::tempdir().unwrap();
    let link = LegLink::default();
    let (tx, mut rx) = mpsc::channel(16);
    link.set(Some(tx));
    let runtime = RemoteRuntime::new(
        RuntimeConfig {
            dir: dir.path().to_path_buf(),
            relay_url: Some("ws://127.0.0.1:9".into()),
            app_version: None,
            durability: easyhub_rt::testing::tokens().durability_io,
            dialer: Arc::new(IdleCore),
            registry: Arc::new(DeviceRegistry::default()),
            section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
            settings: Arc::new(AccessSettings::new(dir.path().to_path_buf(), Arc::new(|| "PC".to_owned()))),
            link,
            events: Arc::new(Quiet),
        },
        Box::new(|_| Box::new(NoEffects)),
    );
    let cancel = CancellationToken::new();
    let live = Arc::new(Live {
        identity: Arc::new(ServerIdentity::generate()),
        pairing_token: "stale-token".into(),
        device: DeviceIdentity { device_id: "dev-1".into(), device_secret: "sec-1".into() },
        controls: Arc::new(ControlRequests::default()),
        cancel: cancel.clone(),
        connection: Mutex::new(cancel.child_token()),
    });
    cancel.cancel();
    runtime.on_open(&live).await;
    assert!(!runtime.inner.state().connected, "cancelled leg must not mark runtime connected");
    assert!(!*runtime.inner.link_up.borrow(), "cancelled leg must not flip link_up true");
    assert!(rx.try_recv().is_err(), "cancelled leg must not emit open envelopes");
}

/// Only a pending handshake frame embeds `hostName`; once a client is established, encrypted
/// frames must decrypt in memory without triggering durability-lane settings reads.
#[tokio::test(flavor = "multi_thread")]
async fn established_client_frames_do_not_read_settings_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let mut relay = Relay::start(true).await;
    let settings_reads = Arc::new(AtomicUsize::new(0));
    let counter = settings_reads.clone();
    let cfg = RuntimeConfig {
        dir: dir.path().to_path_buf(),
        relay_url: Some(format!("ws://127.0.0.1:{}", relay.port)),
        app_version: None,
        durability: easyhub_rt::testing::tokens().durability_io,
        dialer: Arc::new(IdleCore),
        registry: Arc::new(DeviceRegistry::default()),
        section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
        settings: Arc::new(AccessSettings::new(
            dir.path().to_path_buf(),
            Arc::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
                "PC".to_owned()
            }),
        )),
        link: LegLink::default(),
        events: Arc::new(Quiet),
    };
    let runtime = RemoteRuntime::new(cfg, Box::new(|_| Box::new(NoEffects)));
    runtime.prepare().await.unwrap();
    runtime.start(true).await.unwrap();
    let device = relay.leg().await;
    let pairing = runtime.inner.live().unwrap().identity.pairing();
    let mut channel = relay.pair(&device, &pairing, "phone-1", CRED).await;
    // Wait for `on_open`'s background `list_clients` to settle so no background refresh runs during the check.
    runtime.list_clients().await.unwrap();
    assert!(!runtime.inner.state().table.is_pending("phone-1"), "paired client is no longer pending");

    settings_reads.store(0, Ordering::SeqCst);
    let live = runtime.inner.live().unwrap();
    for i in 0..10 {
        let Sealed::Text(sealed) = channel.seal(format!("{{\"ping\":{i}}}").as_bytes(), false).unwrap() else {
            panic!("expected text frame");
        };
        runtime.on_frame(&live, "phone-1", Payload::Text(sealed)).await;
    }
    assert_eq!(settings_reads.load(Ordering::SeqCst), 0, "established frames must not touch AccessSettings / durability lane");
    runtime.close().await;
}

/// A migrated user who saved `{"enabled":false}` must never have remote access started when
/// `DurabilityIo` fails (fail closed) or is transiently full (waits via `submit_wait` and reads
/// the real `disabled` state from disk).
#[tokio::test]
async fn migrated_disabled_user_does_not_start_when_durability_lane_fails_or_is_contended() {
    let dir = tempfile::tempdir().unwrap();
    easyhub_testkit::write(dir.path().join("settings.json"), r#"{"enabled":false}"#);
    let runtime = RemoteRuntime::new(
        RuntimeConfig {
            dir: dir.path().to_path_buf(),
            relay_url: Some("ws://127.0.0.1:9".into()),
            app_version: None,
            durability: easyhub_rt::testing::tokens().durability_io,
            dialer: Arc::new(IdleCore),
            registry: Arc::new(DeviceRegistry::default()),
            section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
            settings: Arc::new(AccessSettings::new(dir.path().to_path_buf(), Arc::new(|| "PC".to_owned())).with_migrated_activation(true)),
            link: LegLink::default(),
            events: Arc::new(Quiet),
        },
        Box::new(|_| Box::new(NoEffects)),
    );

    // Hard lane failure: control boundaries must fail closed without starting a leg.
    {
        let _refuse = easyhub_rt::testing::refuse_jobs_on_this_thread();
        assert!(runtime.start(false).await.is_err(), "start(false) must fail closed when durability lane refuses reads");
        assert!(runtime.inner.state().live.is_none(), "disabled migrated user must not bring up a leg on lane failure");
        assert!(runtime.descriptor().await.is_err(), "descriptor() must fail closed when durability lane refuses reads");
        assert!(runtime.prepare().await.is_err(), "prepare() must fail closed when durability lane refuses reads");
    }

    // Transient backpressure: `submit_wait` waits for room instead of falling back, then reads `disabled: true`.
    let held = easyhub_rt::testing::hold_full(easyhub_rt::LaneKind::DurabilityIo);
    let mut start = Box::pin(runtime.start(false));
    assert!(futures::poll!(start.as_mut()).is_pending(), "start(false) must wait for durability lane room instead of falling back");
    drop(held);
    start.await.unwrap();
    assert!(runtime.inner.state().live.is_none(), "disabled migrated user stays off once durability lane frees");
    runtime.close().await;
}

/// When remote access is disabled on disk, `revoke_client` must fail closed if the durability
/// settings read fails rather than falling back to `disabled: false` and silently returning `null`.
#[tokio::test]
async fn revoke_client_fails_closed_when_disabled_and_durability_lane_fails() {
    let dir = tempfile::tempdir().unwrap();
    easyhub_testkit::write(dir.path().join("settings.json"), r#"{"enabled":false}"#);
    let runtime = RemoteRuntime::new(
        RuntimeConfig {
            dir: dir.path().to_path_buf(),
            relay_url: Some("ws://127.0.0.1:9".into()),
            app_version: None,
            durability: easyhub_rt::testing::tokens().durability_io,
            dialer: Arc::new(IdleCore),
            registry: Arc::new(DeviceRegistry::default()),
            section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
            settings: Arc::new(AccessSettings::new(dir.path().to_path_buf(), Arc::new(|| "PC".to_owned())).with_migrated_activation(true)),
            link: LegLink::default(),
            events: Arc::new(Quiet),
        },
        Box::new(|_| Box::new(NoEffects)),
    );

    // Case 1: first settings read in `start(true)` fails -> fails closed.
    {
        let _refuse = easyhub_rt::testing::refuse_jobs_on_this_thread();
        assert!(runtime.revoke_client(CRED).await.is_err(), "revoke_client must fail closed when start's settings read fails");
    }

    // Case 2: `start(true)` reads `disabled: true` (attempt 0), then `revoke_client`'s own
    // `settings_snapshot_checked()` fails (attempt 1) -> must still fail closed, not return `Ok(Null)`.
    {
        let _refuse = easyhub_rt::testing::refuse_nth_job_on_this_thread(1);
        assert!(runtime.revoke_client(CRED).await.is_err(), "revoke_client must fail closed on settings read failure instead of skipping queue_revoke");
    }

    // Case 3: lane healthy -> queues the revocation durably while disabled.
    runtime.revoke_client(CRED).await.unwrap();
    let roster = runtime.inner.roster().await.unwrap();
    assert!(lock(&roster).pending().iter().any(|id| id == CRED), "revocation queued when disabled");
    runtime.close().await;
}

/// If `close_leg()` + rotation replaces `state.live` and `cfg.link` while an old leg's `on_open`
/// is in flight across the durability-lane settings read, the old leg must not resurrect
/// `connected`, flip `link_up`, or send its stale `pairing_token` onto the rotated leg's link.
#[tokio::test]
async fn stale_leg_on_open_after_rotation_cannot_corrupt_new_leg_state_or_send_old_token() {
    let dir = tempfile::tempdir().unwrap();
    let link = LegLink::default();
    let runtime = RemoteRuntime::new(
        RuntimeConfig {
            dir: dir.path().to_path_buf(),
            relay_url: Some("ws://127.0.0.1:9".into()),
            app_version: None,
            durability: easyhub_rt::testing::tokens().durability_io,
            dialer: Arc::new(IdleCore),
            registry: Arc::new(DeviceRegistry::default()),
            section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
            settings: Arc::new(AccessSettings::new(dir.path().to_path_buf(), Arc::new(|| "PC".to_owned()))),
            link: link.clone(),
            events: Arc::new(Quiet),
        },
        Box::new(|_| Box::new(NoEffects)),
    );

    let make_live = |id: &str, token: &str| {
        let cancel = CancellationToken::new();
        Arc::new(Live {
            identity: Arc::new(ServerIdentity::generate()),
            pairing_token: token.into(),
            device: DeviceIdentity { device_id: id.into(), device_secret: format!("sec-{id}") },
            controls: Arc::new(ControlRequests::default()),
            cancel: cancel.clone(),
            connection: Mutex::new(cancel.child_token()),
        })
    };

    let (tx1, mut rx1) = mpsc::channel(16);
    let live1 = make_live("dev-old", "old-token");
    {
        let mut state = runtime.inner.state();
        state.live = Some(live1.clone());
        link.set(Some(tx1));
    }

    // Pause `on_open(&live1)` while it awaits the durability lane.
    let held = easyhub_rt::testing::hold_full(easyhub_rt::LaneKind::DurabilityIo);
    let mut open1 = Box::pin(runtime.on_open(&live1));
    assert!(futures::poll!(open1.as_mut()).is_pending());

    // Close the old leg atomically (as `suspend()` / `rotate()` does) and install a rotated leg.
    runtime.close_leg();
    assert!(live1.cancel.is_cancelled(), "close_leg must cancel the taken leg under state lock");
    assert!(!*runtime.inner.link_up.borrow(), "close_leg must clear link_up");
    assert!(!link.send(&json!({ "type": "probe" })), "close_leg must clear cfg.link");

    let (tx2, mut rx2) = mpsc::channel(16);
    let live2 = make_live("dev-new", "new-token");
    {
        let mut state = runtime.inner.state();
        state.live = Some(live2.clone());
        link.set(Some(tx2));
    }

    drop(held);
    open1.await;

    assert!(!runtime.inner.state().connected, "stale leg on_open must not mark rotated leg connected");
    assert!(!*runtime.inner.link_up.borrow(), "stale leg on_open must not flip link_up true");
    assert!(rx1.try_recv().is_err(), "closed old leg must receive no open envelopes");
    assert!(rx2.try_recv().is_err(), "stale leg must never send old pairing_token onto rotated leg's link");

    // Even an uncancelled non-current `Arc<Live>` fails the `Arc::ptr_eq` check under state lock.
    let foreign = make_live("dev-foreign", "foreign-token");
    runtime.on_open(&foreign).await;
    assert!(!runtime.inner.state().connected, "non-current leg must not mark runtime connected");
    assert!(!*runtime.inner.link_up.borrow(), "non-current leg must not flip link_up true");
    assert!(rx2.try_recv().is_err(), "non-current leg must not send open envelopes onto current link");
    runtime.close().await;
}

/// A stale leg's `on_lost` or `on_client_open` arriving after rotation must not disconnect the
/// active leg, close its clients, or open/send challenges on the rotated leg's link.
#[tokio::test]
async fn stale_leg_on_lost_and_on_client_open_do_not_affect_rotated_leg() {
    let dir = tempfile::tempdir().unwrap();
    let link = LegLink::default();
    let runtime = RemoteRuntime::new(
        RuntimeConfig {
            dir: dir.path().to_path_buf(),
            relay_url: Some("ws://127.0.0.1:9".into()),
            app_version: None,
            durability: easyhub_rt::testing::tokens().durability_io,
            dialer: Arc::new(IdleCore),
            registry: Arc::new(DeviceRegistry::default()),
            section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
            settings: Arc::new(AccessSettings::new(dir.path().to_path_buf(), Arc::new(|| "PC".to_owned()))),
            link: link.clone(),
            events: Arc::new(Quiet),
        },
        Box::new(|_| Box::new(NoEffects)),
    );
    runtime.prepare().await.unwrap();

    let make_live = |id: &str| {
        let cancel = CancellationToken::new();
        Arc::new(Live {
            identity: Arc::new(ServerIdentity::generate()),
            pairing_token: format!("tok-{id}"),
            device: DeviceIdentity { device_id: id.into(), device_secret: format!("sec-{id}") },
            controls: Arc::new(ControlRequests::default()),
            cancel: cancel.clone(),
            connection: Mutex::new(cancel.child_token()),
        })
    };

    let stale = make_live("dev-old");
    let current = make_live("dev-new");
    let (tx2, mut rx2) = mpsc::channel(16);
    {
        let mut state = runtime.inner.state();
        state.live = Some(current);
        state.connected = true;
        runtime.inner.link_up.send_replace(true);
        link.set(Some(tx2));
    }

    runtime.on_lost(&stale).await;
    assert!(runtime.inner.state().connected, "stale leg on_lost must not drop active leg connected state");
    assert!(*runtime.inner.link_up.borrow(), "stale leg on_lost must not drop active leg link_up");

    runtime.on_client_open(&stale, "stale-phone", CRED).await;
    assert!(runtime.inner.state().table.generation_of("stale-phone").is_none(), "stale leg must not open client on active leg");
    assert!(rx2.try_recv().is_err(), "stale leg must not send challenge onto active leg's link");
    runtime.close().await;
}

/// If `roster()` fails to load (e.g. durability lane refuses jobs), `on_client_open` must fail
/// closed instead of admitting a revoked credential or sending an E2EE challenge.
#[tokio::test]
async fn on_client_open_fails_closed_when_roster_load_fails() {
    let dir = tempfile::tempdir().unwrap();
    let durability = easyhub_rt::testing::tokens().durability_io;
    let seed_dir = dir.path().to_path_buf();
    durability
        .submit(&CancellationToken::new(), move |lane| {
            let mut seed = Roster::load(lane, &seed_dir).unwrap();
            seed.queue_revoke(lane, CRED).unwrap();
        })
        .unwrap()
        .await
        .unwrap();

    let link = LegLink::default();
    let runtime = RemoteRuntime::new(
        RuntimeConfig {
            dir: dir.path().to_path_buf(),
            relay_url: Some("ws://127.0.0.1:9".into()),
            app_version: None,
            durability,
            dialer: Arc::new(IdleCore),
            registry: Arc::new(DeviceRegistry::default()),
            section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
            settings: Arc::new(AccessSettings::new(dir.path().to_path_buf(), Arc::new(|| "PC".to_owned()))),
            link: link.clone(),
            events: Arc::new(Quiet),
        },
        Box::new(|_| Box::new(NoEffects)),
    );
    let cancel = CancellationToken::new();
    let live = Arc::new(Live {
        identity: Arc::new(ServerIdentity::generate()),
        pairing_token: "tok-live".into(),
        device: DeviceIdentity { device_id: "dev-live".into(), device_secret: "sec-live".into() },
        controls: Arc::new(ControlRequests::default()),
        cancel: cancel.clone(),
        connection: Mutex::new(cancel.child_token()),
    });
    let (tx, mut rx) = mpsc::channel(16);
    {
        let mut state = runtime.inner.state();
        state.live = Some(live.clone());
        state.connected = true;
        link.set(Some(tx));
    }

    let recv_json = |rx: &mut mpsc::Receiver<Outgoing>| -> Value {
        let Outgoing::Text(text) = rx.try_recv().expect("expected outgoing text frame") else {
            panic!("expected text frame");
        };
        serde_json::from_str(&text).unwrap()
    };

    {
        let _refuse = easyhub_rt::testing::refuse_jobs_on_this_thread();
        runtime.on_client_open(&live, "revoked-phone", CRED).await;
        assert!(runtime.inner.state().table.generation_of("revoked-phone").is_none(), "client must not open when roster cannot be read");
        let closed = recv_json(&mut rx);
        assert_eq!(closed["type"], "close-client");
        assert_eq!(closed["clientId"], "revoked-phone");
        assert_eq!(closed["reason"], "remote roster unavailable");
        assert!(rx.try_recv().is_err(), "no E2EE challenge may be sent on fail-closed refusal");

        runtime.on_client_open(&live, "anon-phone", "").await;
        let closed_anon = recv_json(&mut rx);
        assert_eq!(closed_anon["type"], "close-client");
        assert_eq!(closed_anon["clientId"], "anon-phone");
        assert_eq!(closed_anon["reason"], UNPAIRED_CLOSE);
    }

    // Once the durability lane recovers, the roster loads and rejects the revoked credential as unpaired.
    runtime.on_client_open(&live, "revoked-phone-2", CRED).await;
    assert!(runtime.inner.state().table.generation_of("revoked-phone-2").is_none());
    let closed_revoked = recv_json(&mut rx);
    assert_eq!(closed_revoked["type"], "close-client");
    assert_eq!(closed_revoked["clientId"], "revoked-phone-2");
    assert_eq!(closed_revoked["reason"], UNPAIRED_CLOSE);
    runtime.close().await;
}

/// Stale leg `Inbound::NativePushResult` and `Inbound::Media` events arriving after rotation must
/// not remove tokens from the active leg's native push store or emit media responses on its link.
#[tokio::test]
async fn stale_leg_inbound_media_and_native_push_cannot_affect_rotated_leg() {
    let dir = tempfile::tempdir().unwrap();
    let durability = easyhub_rt::testing::tokens().durability_io;
    let token = "ab".repeat(32);
    let phone_key = generate_claim_key_pair().public_key;
    let seed_dir = dir.path().to_path_buf();
    let seed_token = token.clone();
    let store = durability
        .submit(&CancellationToken::new(), move |lane| {
            let mut store = NativePushStore::load(lane, &seed_dir).unwrap();
            store
                .register(
                    lane,
                    &NativePushInput {
                        client_id: CRED,
                        platform: &json!("apns"),
                        token: &json!(seed_token),
                        public_key: &json!(phone_key),
                        sandbox: Some(&json!(false)),
                    },
                    1,
                )
                .unwrap();
            store
        })
        .unwrap()
        .await
        .unwrap();
    let store = Arc::new(Mutex::new(store));

    let link = LegLink::default();
    let runtime = RemoteRuntime::new(
        RuntimeConfig {
            dir: dir.path().to_path_buf(),
            relay_url: Some("ws://127.0.0.1:9".into()),
            app_version: None,
            durability,
            dialer: Arc::new(IdleCore),
            registry: Arc::new(DeviceRegistry::default()),
            section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
            settings: Arc::new(AccessSettings::new(dir.path().to_path_buf(), Arc::new(|| "PC".to_owned()))),
            link: link.clone(),
            events: Arc::new(Quiet),
        },
        Box::new(|_| Box::new(NoEffects)),
    );

    let make_live = |id: &str| {
        let cancel = CancellationToken::new();
        Arc::new(Live {
            identity: Arc::new(ServerIdentity::generate()),
            pairing_token: format!("tok-{id}"),
            device: DeviceIdentity { device_id: id.into(), device_secret: format!("sec-{id}") },
            controls: Arc::new(ControlRequests::default()),
            cancel: cancel.clone(),
            connection: Mutex::new(cancel.child_token()),
        })
    };
    let stale = make_live("dev-old");
    let current = make_live("dev-new");
    let (tx2, mut rx2) = mpsc::channel(16);
    {
        let mut state = runtime.inner.state();
        state.live = Some(current);
        state.connected = true;
        state.native = Some(store.clone());
        link.set(Some(tx2));
    }

    runtime.on_inbound(&stale, Inbound::NativePushResult(json!({ "type": "native-push-result", "ok": false, "invalidToken": true, "token": token }))).await;
    assert_eq!(lock(&store).list().len(), 1, "stale leg NativePushResult must not mutate active leg's NativePushStore");

    runtime
        .on_inbound(&stale, Inbound::Media(json!({ "type": "media-request", "id": "m1", "kind": "gallery", "assetId": "a1", "variant": "full", "sid": "s1" })))
        .await;
    tokio::task::yield_now().await;
    assert!(rx2.try_recv().is_err(), "stale leg media-request must not emit responses onto active leg's link");
    runtime.close().await;
}

/// Control boundaries (`prepare` and `revoke_client` while disabled) wait on transient
/// `DurabilityIo` saturation via `submit_wait` rather than failing spuriously with `LaneFull`.
#[tokio::test]
async fn control_boundaries_wait_under_transient_durability_contention() {
    let dir = tempfile::tempdir().unwrap();
    easyhub_testkit::write(dir.path().join("settings.json"), r#"{"enabled":false}"#);
    let runtime = RemoteRuntime::new(
        RuntimeConfig {
            dir: dir.path().to_path_buf(),
            relay_url: Some("ws://127.0.0.1:9".into()),
            app_version: None,
            durability: easyhub_rt::testing::tokens().durability_io,
            dialer: Arc::new(IdleCore),
            registry: Arc::new(DeviceRegistry::default()),
            section: Arc::new(RemoteSection::new(Arc::new(Silent), RemoteSectionValue::default())),
            settings: Arc::new(AccessSettings::new(dir.path().to_path_buf(), Arc::new(|| "PC".to_owned())).with_migrated_activation(true)),
            link: LegLink::default(),
            events: Arc::new(Quiet),
        },
        Box::new(|_| Box::new(NoEffects)),
    );

    let held = easyhub_rt::testing::hold_full(easyhub_rt::LaneKind::DurabilityIo);
    let mut prep = Box::pin(runtime.prepare());
    assert!(futures::poll!(prep.as_mut()).is_pending(), "prepare() must wait when durability lane is saturated");
    drop(held);
    prep.await.unwrap();

    let held = easyhub_rt::testing::hold_full(easyhub_rt::LaneKind::DurabilityIo);
    let mut revoke = Box::pin(runtime.revoke_client(CRED));
    assert!(futures::poll!(revoke.as_mut()).is_pending(), "revoke_client() must wait when durability lane is saturated");
    drop(held);
    revoke.await.unwrap();
    let roster = runtime.inner.roster().await.unwrap();
    assert!(lock(&roster).pending().iter().any(|id| id == CRED), "revocation queued after contention clears");
    runtime.close().await;
}
