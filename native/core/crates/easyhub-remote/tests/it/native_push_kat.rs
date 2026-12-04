//! Known answer: the native-push test vector
//! (fixed ephemeral key and IV) must produce the same `mx`, and the phone half must open it.
//! The collapse key is the one the collapse-key expression gives for the same input.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use easyhub_remote::push::native_crypto::{NativePushContent, Reason, collapse_key, encrypt_native_push};

const DEVICE_PUBLIC: &str = "BA3gsNuflWc_YtOOjL4UlR6XsAjDlhnotjRhlhX8bD2uYLd8QaH-VWyEfF8_Q92IyBYFsmuaJEWaMF0OYB5m71o";
const EPHEMERAL: &str = "iXlhZqRfCiv2mye1cYq3RnadfOjcm1cnd1ufrqaClCM";
const IV: &str = "AAECAwQFBgcICQoL";
const MX: &str = "eyJ2IjoxLCJlcGsiOiJCSjFpcjg2WXlVUHpwdjBPaUpiRDF3VzdsR3k1eDFXNm40azk2aXIybF9Yci15TEd0QmM5ZFF4M21wOEhreFJHVTFOTGFQNlZCSU04RG5IRGE4OHE0ZTAiLCJpdiI6IkFBRUNBd1FGQmdjSUNRb0wiLCJjdCI6IjlPYWs1LVJZTW55WGF4bUR3VmpFQ1ZLR1VicmkxMWtqT3RTeFNzblkwY2VLMGNiRUM0MXBlc09mQnlsVlRQYm5HbExJWTZfV2tqY3JFd2V4TThqUGxicE41S19PX18yQ0dCTEhkOGcwYlp3N3NvcEFMc19mbnpaNFA1Zy1yd3EzVUEwT2haMG5ZcUJkVW9NSmIwVFh5b1BBa3REQ25xNWZfZnYwU0s1LUpzNnVKc04welRjaFE2eFF5NGlyMWlmdVBtbXFzOVpGT1dLTEh3In0";

#[test]
fn mx_equals_the_node_vector() {
    let ephemeral = p256::SecretKey::from_slice(&URL_SAFE_NO_PAD.decode(EPHEMERAL).unwrap()).unwrap();
    let iv: [u8; 12] = URL_SAFE_NO_PAD.decode(IV).unwrap().try_into().unwrap();
    let content = NativePushContent {
        title: "EasyHub".into(),
        body: "Build finished: 42 tests passed".into(),
        session_id: "session-1".into(),
        reason: Reason::ApprovalPending,
        approval_id: Some("approval-1".into()),
        allow_once: None,
        host_id: None,
    };
    assert_eq!(encrypt_native_push(DEVICE_PUBLIC, &content, &ephemeral, iv).unwrap(), MX);
}

#[test]
fn collapse_key_equals_node() {
    assert_eq!(collapse_key("session-1", Reason::ApprovalPending), "NWeqTsKkMR6iyFtOWGVouZsIFMh-iWMr");
}
