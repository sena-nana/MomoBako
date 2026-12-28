//! 钥匙、配对码和签名。算法和浏览器扩展的 `protocol.js` 是同一套，两边的测试读同一份样例
//! （`tests/fixtures/external-api-signing.json`）。

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub(super) const KEY_HEADER: &str = "X-Momo-Key";
pub(super) const TIME_HEADER: &str = "X-Momo-Time";
pub(super) const NONCE_HEADER: &str = "X-Momo-Nonce";
pub(super) const SIGNATURE_HEADER: &str = "X-Momo-Signature";

/// 请求写的时间最多差多久。
pub(super) const TIME_WINDOW_MS: i64 = 60_000;
/// Crockford base32：没有 I、L、O、U，不容易看错。
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_PREFIX: &str = "momo-";
/// 128 位钥匙加 2 位校验，每个字 5 位。
const CODE_LENGTH: usize = 26;

/// 一把钥匙。
#[derive(Clone)]
pub(super) struct Key(Vec<u8>);

/// 请求签名盖住的东西。
pub(super) struct SignedParts<'a> {
    pub(super) method: &'a str,
    /// 路径和查询。
    pub(super) target: &'a str,
    pub(super) port: u16,
    pub(super) time: &'a str,
    pub(super) nonce: &'a str,
    pub(super) body: &'a [u8],
}

impl SignedParts<'_> {
    fn text(&self) -> String {
        format!(
            "MOMO1-REQUEST\n{}\n{}\n{}\n{}\n{}\n{}",
            self.method,
            self.target,
            self.port,
            self.time,
            self.nonce,
            body_hash(self.body)
        )
    }
}

impl Key {
    /// 随机的 128 位钥匙。
    pub(super) fn random() -> Result<Self, String> {
        Ok(Self(random_bytes::<16>()?.to_vec()))
    }

    pub(super) fn from_hex(text: &str) -> Option<Self> {
        hex::decode(text)
            .ok()
            .filter(|bytes| bytes.len() >= 16)
            .map(Self)
    }

    pub(super) fn to_hex(&self) -> String {
        hex::encode(&self.0)
    }

    fn mac(&self, text: &str) -> Hmac<Sha256> {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.0).expect("HMAC accepts keys of any length");
        mac.update(text.as_bytes());
        mac
    }

    fn digest(&self, text: &str) -> String {
        hex::encode(self.mac(text).finalize().into_bytes())
    }

    /// 编号由钥匙算出来，说出编号不会泄露钥匙。
    pub(super) fn id(&self) -> String {
        self.digest("MOMO1-ID")[..16].to_string()
    }

    pub(super) fn sign_request(&self, parts: &SignedParts<'_>) -> String {
        self.digest(&parts.text())
    }

    /// 核对请求签名，比较用时和内容无关。
    pub(super) fn verifies(&self, parts: &SignedParts<'_>, signature: &str) -> bool {
        hex::decode(signature)
            .is_ok_and(|signature| self.mac(&parts.text()).verify_slice(&signature).is_ok())
    }

    /// 回答的签名。`nonce` 是请求里的，别的请求的回答拿来充数过不了。
    pub(super) fn sign_response(&self, port: u16, nonce: &str, status: u16, body: &[u8]) -> String {
        self.digest(&format!(
            "MOMO1-RESPONSE\n{port}\n{nonce}\n{status}\n{}",
            body_hash(body)
        ))
    }

    /// 码只用一次：配对以后两边各自算出长期的钥匙，码本身不再认。
    pub(super) fn lasting(&self, nonce: &str, salt: &str) -> Self {
        let bytes = self
            .mac(&format!("MOMO1-KEY\n{nonce}\n{salt}"))
            .finalize()
            .into_bytes();
        Self(bytes.to_vec())
    }

    /// 写成给人贴的码。
    pub(super) fn code(&self) -> String {
        let mut bits = self
            .0
            .iter()
            .fold(0_u128, |all, byte| all << 8 | u128::from(*byte));
        let check = Sha256::digest(&self.0)[0] >> 6;
        // 130 位放不进 u128，末尾一个字单独算：钥匙的低 3 位接 2 位校验。
        let last = ((bits & 0b111) as usize) << 2 | usize::from(check);
        bits >>= 3;
        let mut letters = vec![ALPHABET[last]];
        while letters.len() < CODE_LENGTH {
            letters.push(ALPHABET[(bits & 0b1_1111) as usize]);
            bits >>= 5;
        }
        letters.reverse();
        let groups = letters
            .chunks(4)
            .map(|group| String::from_utf8_lossy(group).into_owned())
            .collect::<Vec<_>>();
        format!("{CODE_PREFIX}{}", groups.join("-"))
    }
}

/// 随机数平时记多久。时间窗一过本来就不收了，多记的一天防的是时钟往回调：旧请求的时间又落回窗里。
const NONCE_KEEP: Duration = Duration::from_secs(24 * 60 * 60);
/// 记到这么多就只留时间窗用得着的，免得一个程序不停地发把内存占满。
const NONCE_ROOM: usize = 100_000;

/// 用过的随机数，不许再来一次。只记签名对的，别人塞不进来。
#[derive(Default)]
pub(super) struct NonceLog(HashMap<(String, String), Instant>);

impl NonceLog {
    /// 第一次见到时记下并返回真。
    pub(super) fn first_time(&mut self, key_id: &str, nonce: &str) -> bool {
        let keep = if self.0.len() < NONCE_ROOM {
            NONCE_KEEP
        } else {
            Duration::from_millis(2 * TIME_WINDOW_MS.unsigned_abs())
        };
        self.0.retain(|_, seen| seen.elapsed() <= keep);
        self.0
            .insert((key_id.to_string(), nonce.to_string()), Instant::now())
            .is_none()
    }
}

/// 随机数的样子：32 个十六进制字。
pub(super) fn is_nonce(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn nonce() -> Result<String, String> {
    random_bytes::<16>().map(hex::encode)
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|error| format!("取不到随机数：{error}"))?;
    Ok(bytes)
}

fn body_hash(body: &[u8]) -> String {
    hex::encode(Sha256::digest(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 和扩展的 `protocol.js` 对同一份样例，两边算出来的必须一字不差。
    #[test]
    fn matches_the_shared_vectors() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/external-api-signing.json"
        ))
        .expect("vectors");
        let text = |at: &str| {
            vectors
                .pointer(at)
                .and_then(|value| value.as_str())
                .expect("text")
        };
        let key = Key::from_hex(text("/key")).expect("key");
        assert_eq!(key.code(), text("/code"));
        assert_eq!(key.id(), text("/keyId"));
        let port = vectors["port"].as_u64().expect("port") as u16;
        let parts = SignedParts {
            method: text("/request/method"),
            target: text("/request/target"),
            port,
            time: text("/request/time"),
            nonce: text("/request/nonce"),
            body: text("/request/body").as_bytes(),
        };
        assert_eq!(key.sign_request(&parts), text("/request/signature"));
        assert!(key.verifies(&parts, text("/request/signature")));
        assert!(!key.verifies(
            &SignedParts {
                port: port + 1,
                ..parts
            },
            text("/request/signature")
        ));
        assert_eq!(
            key.sign_response(
                port,
                text("/request/nonce"),
                200,
                text("/response/body").as_bytes()
            ),
            text("/response/signature")
        );
        let lasting = key.lasting(text("/request/nonce"), text("/salt"));
        assert_eq!(lasting.to_hex(), text("/lastingKey"));
    }

    #[test]
    fn a_nonce_counts_once_per_key() {
        let mut log = NonceLog::default();
        assert!(log.first_time("a", "1"));
        assert!(!log.first_time("a", "1"));
        assert!(log.first_time("b", "1"));
    }
}
