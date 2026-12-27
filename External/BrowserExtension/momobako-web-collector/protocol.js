// 配对码和签名。算法和 MomoBako 的 `external_api/signing.rs` 是同一套，两边的测试读同一份样例
// （`tests/fixtures/external-api-signing.json`）。合同见 `docs/api-design.md`。

const ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const CODE_LENGTH = 26;
const encoder = new TextEncoder();

export function toHex(bytes) {
  return [...new Uint8Array(bytes)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

export function fromHex(text) {
  return Uint8Array.from(text.match(/../g) ?? [], (pair) => parseInt(pair, 16));
}

/** 32 个十六进制字的随机数。 */
export function randomNonce() {
  return toHex(crypto.getRandomValues(new Uint8Array(16)));
}

/**
 * 把贴进来的码还原成钥匙。26 个字各 5 位：前 128 位是钥匙，最后 2 位核对抄没抄错。
 * 大小写、空格和连字符都不讲究，容易看错的 O、I、L 当成 0 和 1。不对时返回 null。
 */
export async function keyFromCode(text) {
  const letters = text
    .toUpperCase()
    .replace(/[\s-]/g, "")
    .replace(/^M[O0]M[O0]/, "")
    .replace(/O/g, "0")
    .replace(/[IL]/g, "1");
  if (letters.length !== CODE_LENGTH) return null;
  let bits = 0n;
  for (const letter of letters) {
    const value = ALPHABET.indexOf(letter);
    if (value < 0) return null;
    bits = (bits << 5n) | BigInt(value);
  }
  const key = (bits >> 2n).toString(16).padStart(32, "0");
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", fromHex(key)));
  return BigInt(digest[0] >> 6) === (bits & 3n) ? key : null;
}

async function hmacKey(key) {
  return crypto.subtle.importKey("raw", fromHex(key), { name: "HMAC", hash: "SHA-256" }, false, [
    "sign",
    "verify",
  ]);
}

async function mac(key, text) {
  return toHex(await crypto.subtle.sign("HMAC", await hmacKey(key), encoder.encode(text)));
}

async function bodyHash(body) {
  return toHex(await crypto.subtle.digest("SHA-256", typeof body === "string" ? encoder.encode(body) : body));
}

/** 编号由钥匙算出来，说出编号不会泄露钥匙。 */
export async function keyId(key) {
  return (await mac(key, "MOMO1-ID")).slice(0, 16);
}

/** 请求的签名头。签名盖住方法、路径、端口、时间、随机数和正文，改一处或转到别的端口都不认。 */
export async function signRequest(key, { method, target, port, time, nonce, body }) {
  const text = ["MOMO1-REQUEST", method, target, port, time, nonce, await bodyHash(body)].join("\n");
  return {
    "X-Momo-Key": await keyId(key),
    "X-Momo-Time": String(time),
    "X-Momo-Nonce": nonce,
    "X-Momo-Signature": await mac(key, text),
  };
}

/** 回答是不是握着同一把钥匙的 MomoBako 给这次请求的。比较交给 WebCrypto，用时和内容无关。 */
export async function verifyResponse(key, { port, nonce, status, body, signature }) {
  if (!/^[0-9a-f]{64}$/.test(signature ?? "")) return false;
  const text = ["MOMO1-RESPONSE", port, nonce, status, await bodyHash(body)].join("\n");
  return crypto.subtle.verify("HMAC", await hmacKey(key), fromHex(signature), encoder.encode(text));
}

/** 码只用一次，配对以后两边各自算出长期的钥匙。 */
export async function lastingKey(codeKey, nonce, salt) {
  return mac(codeKey, `MOMO1-KEY\n${nonce}\n${salt}`);
}
