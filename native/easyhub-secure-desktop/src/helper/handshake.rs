//! Mutual HMAC-SHA256 handshake state machine for the secure-desktop session helper.

use crate::log;
use crate::protocol::{self, Message, PROTOCOL_VERSION};
use crate::security::{InstallState, client_auth_tag, decode_nonce, generate_nonce, secret_matches, server_auth_tag};

fn send_control(io: &mut impl std::io::Write, message: &Message) {
    let _ = protocol::write_all(io, &protocol::encode_control(message));
}

/// The outcome of feeding one control frame to the [`Handshake`].
pub(super) enum HandshakeStep {
    /// Progress made (e.g. `server-auth` sent); keep reading.
    Continue,
    /// Mutual authentication complete; `server-hello` has been sent.
    Done,
    /// Wrong protocol, a failed/forged MAC, or an out-of-order message. The
    /// caller drops the client. The secret is never put on the wire or logged.
    Fail,
}

pub(super) enum Handshake {
    /// Waiting for the client's opening `client-hello` (its nonce).
    AwaitingHello,
    /// `server-auth` sent; waiting for the client's `client-auth` reply.
    AwaitingAuth { client_nonce: Vec<u8>, server_nonce: Vec<u8> },
    /// Mutually authenticated; `server-hello` sent. Keeps this connection's
    /// server nonce, which every control grant on it is bound to.
    Done { server_nonce: Vec<u8> },
}

impl Handshake {
    pub(super) fn new() -> Self {
        Handshake::AwaitingHello
    }

    pub(super) fn is_done(&self) -> bool {
        matches!(self, Handshake::Done { .. })
    }

    /// The connection's server nonce, once authenticated.
    pub(super) fn connection_nonce(&self) -> Option<&[u8]> {
        match self {
            Handshake::Done { server_nonce } => Some(server_nonce),
            _ => None,
        }
    }

    /// Generic over the writer so the state machine is unit-tested against an
    /// in-memory fake client; production passes the pipe.
    pub(super) fn advance<W: std::io::Write>(&mut self, io: &mut W, state: &InstallState, desktop: &str, message: Message) -> HandshakeStep {
        match self {
            Handshake::AwaitingHello => {
                let Message::ClientHello { protocol: version, client_nonce } = message else {
                    log::event("helper", "handshake rejected: expected client-hello");
                    return HandshakeStep::Fail;
                };
                if version != PROTOCOL_VERSION {
                    send_control(io, &Message::error("protocol_mismatch", format!("helper speaks protocol {PROTOCOL_VERSION}")));
                    log::event("helper", "handshake rejected: protocol mismatch");
                    return HandshakeStep::Fail;
                }
                let Some(client_nonce) = decode_nonce(&client_nonce) else {
                    log::event("helper", "handshake rejected: malformed client nonce");
                    return HandshakeStep::Fail;
                };
                let server_nonce_b64 = generate_nonce();
                let Some(server_nonce) = decode_nonce(&server_nonce_b64) else {
                    log::event("helper", "handshake aborted: nonce generation failed");
                    return HandshakeStep::Fail;
                };
                // The server proves knowledge of the secret before the client
                // reveals anything, so a secret-less client learns nothing.
                let mac = server_auth_tag(&state.secret, &client_nonce, &server_nonce);
                let reply = Message::ServerAuth { protocol: PROTOCOL_VERSION, server_nonce: server_nonce_b64, mac };
                if protocol::write_all(io, &protocol::encode_control(&reply)).is_err() {
                    return HandshakeStep::Fail;
                }
                *self = Handshake::AwaitingAuth { client_nonce, server_nonce };
                HandshakeStep::Continue
            }
            Handshake::AwaitingAuth { client_nonce, server_nonce } => {
                let client_nonce = client_nonce.clone();
                let server_nonce = server_nonce.clone();
                let Message::ClientAuth { mac } = message else {
                    log::event("helper", "handshake rejected: expected client-auth");
                    return HandshakeStep::Fail;
                };
                let expected = client_auth_tag(&state.secret, &server_nonce, &client_nonce);
                if !secret_matches(&expected, &mac) {
                    send_control(io, &Message::error("unauthorized", "authentication failed"));
                    log::event("helper", "handshake rejected: client authentication failed");
                    return HandshakeStep::Fail;
                }
                let session = super::session_id();
                let hello = Message::ServerHello {
                    protocol: PROTOCOL_VERSION,
                    version: env!("CARGO_PKG_VERSION").to_string(),
                    session,
                    desktop: desktop.to_string(),
                    locked: crate::desktop::session_locked(session),
                };
                if protocol::write_all(io, &protocol::encode_control(&hello)).is_err() {
                    return HandshakeStep::Fail;
                }
                *self = Handshake::Done { server_nonce };
                log::event("helper", "client authenticated");
                HandshakeStep::Done
            }
            Handshake::Done { .. } => HandshakeStep::Done,
        }
    }
}
