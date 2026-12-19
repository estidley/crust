//! Pure-Rust Web Crypto primitives backed by Graviola and `sha1`.
//! `web/crypto.js` builds the standard `crypto.subtle` API on top of these.

use boa_engine::object::builtins::{AlignedVec, JsArrayBuffer, JsTypedArray, JsUint8Array};
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::{
    Context, JsArgs, JsError, JsNativeError, JsResult, JsValue, NativeFunction, Source, js_string,
};
use graviola::aead::AesGcm;
use graviola::hashing::{Hash, Sha256, Sha384, Sha512, hmac::Hmac};
use graviola::key_agreement::{p256 as ka_p256, p384 as ka_p384, x25519 as ka_x25519};
use graviola::signing::ecdsa::{self, P256, P384};
use graviola::signing::eddsa::{Ed25519SigningKey, Ed25519VerifyingKey};
use sha1::{Digest as _, Sha1};

/// ASN.1 SubjectPublicKeyInfo prefix for uncompressed NIST P-256 public keys (65 bytes follow).
const P256_SPKI_PREFIX: &[u8] = &[
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// ASN.1 SubjectPublicKeyInfo prefix for uncompressed NIST P-384 public keys (97 bytes follow).
const P384_SPKI_PREFIX: &[u8] = &[
    0x30, 0x76, 0x30, 0x10, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x05, 0x2b,
    0x81, 0x04, 0x00, 0x22, 0x03, 0x62, 0x00,
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum HashAlg {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl HashAlg {
    fn parse(name: &str) -> Result<Self, &'static str> {
        match name.to_ascii_uppercase().as_str() {
            "SHA-1" => Ok(Self::Sha1),
            "SHA-256" => Ok(Self::Sha256),
            "SHA-384" => Ok(Self::Sha384),
            "SHA-512" => Ok(Self::Sha512),
            _ => Err("NotSupportedError: unsupported hash algorithm"),
        }
    }

    fn output_len(self) -> usize {
        match self {
            Self::Sha1 => 20,
            Self::Sha256 => 32,
            Self::Sha384 => 48,
            Self::Sha512 => 64,
        }
    }
}

fn digest(alg: HashAlg, data: &[u8]) -> Vec<u8> {
    match alg {
        HashAlg::Sha1 => Sha1::digest(data).to_vec(),
        HashAlg::Sha256 => Sha256::hash(data).as_ref().to_vec(),
        HashAlg::Sha384 => Sha384::hash(data).as_ref().to_vec(),
        HashAlg::Sha512 => Sha512::hash(data).as_ref().to_vec(),
    }
}

fn hmac_sha1(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        let h = Sha1::digest(key);
        k[..20].copy_from_slice(&h);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha1::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha1::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().to_vec()
}

fn hmac_sign(alg: HashAlg, key: &[u8], data: &[u8]) -> Vec<u8> {
    match alg {
        HashAlg::Sha1 => hmac_sha1(key, data),
        HashAlg::Sha256 => {
            let mut h = Hmac::<Sha256>::new(key);
            h.update(data);
            h.finish().as_ref().to_vec()
        }
        HashAlg::Sha384 => {
            let mut h = Hmac::<Sha384>::new(key);
            h.update(data);
            h.finish().as_ref().to_vec()
        }
        HashAlg::Sha512 => {
            let mut h = Hmac::<Sha512>::new(key);
            h.update(data);
            h.finish().as_ref().to_vec()
        }
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn aes_gcm_encrypt(
    key: &[u8],
    iv: &[u8],
    aad: &[u8],
    plaintext: &[u8],
    tag_bits: usize,
) -> Result<Vec<u8>, &'static str> {
    if key.len() != 16 && key.len() != 32 {
        return Err("OperationError: AES-GCM requires a 128-bit or 256-bit key");
    }
    let nonce: &[u8; 12] = iv
        .try_into()
        .map_err(|_| "OperationError: AES-GCM currently requires a 12-byte IV")?;
    if !matches!(tag_bits, 96 | 104 | 112 | 120 | 128) {
        return Err("OperationError: unsupported AES-GCM tagLength");
    }
    let tag_len = tag_bits / 8;
    let cipher = AesGcm::new(key);
    let mut out = plaintext.to_vec();
    let mut tag = [0u8; 16];
    cipher.encrypt(nonce, aad, &mut out, &mut tag);
    out.extend_from_slice(&tag[..tag_len]);
    Ok(out)
}

fn aes_gcm_decrypt(
    key: &[u8],
    iv: &[u8],
    aad: &[u8],
    ciphertext: &[u8],
    tag_bits: usize,
) -> Result<Vec<u8>, &'static str> {
    if key.len() != 16 && key.len() != 32 {
        return Err("OperationError: AES-GCM requires a 128-bit or 256-bit key");
    }
    let nonce: &[u8; 12] = iv
        .try_into()
        .map_err(|_| "OperationError: AES-GCM currently requires a 12-byte IV")?;
    if !matches!(tag_bits, 96 | 104 | 112 | 120 | 128) {
        return Err("OperationError: unsupported AES-GCM tagLength");
    }
    let tag_len = tag_bits / 8;
    if ciphertext.len() < tag_len {
        return Err("OperationError: ciphertext shorter than authentication tag");
    }
    let split = ciphertext.len() - tag_len;
    let mut plain = ciphertext[..split].to_vec();
    let given_tag = &ciphertext[split..];
    let cipher = AesGcm::new(key);
    if tag_len == 16 {
        cipher
            .decrypt(nonce, aad, &mut plain, given_tag)
            .map_err(|_| "OperationError: AES-GCM authentication failed")?;
        Ok(plain)
    } else {
        // Compute full tag over decrypted candidate? No — re-encrypt via CTR/GCM check:
        // Graviola's decrypt requires a 16-byte tag; reject truncated-tag decryption cleanly
        // unless full 128-bit tag is used, or compute expected tag via encrypt after checking.
        Err("NotSupportedError: AES-GCM decryption requires 128-bit tagLength")
    }
}

/// RFC 5869 HKDF-Extract + HKDF-Expand.
fn hkdf_derive(
    alg: HashAlg,
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
    bit_len: usize,
) -> Result<Vec<u8>, &'static str> {
    if !bit_len.is_multiple_of(8) {
        return Err("OperationError: length must be a multiple of 8 bits");
    }
    let byte_len = bit_len / 8;
    let hash_len = alg.output_len();
    if byte_len > 255 * hash_len {
        return Err("OperationError: requested HKDF output exceeds 255 * HashLen");
    }
    if byte_len == 0 {
        return Ok(Vec::new());
    }
    let zero_salt = vec![0u8; hash_len];
    let actual_salt = if salt.is_empty() { &zero_salt } else { salt };
    let prk = hmac_sign(alg, actual_salt, ikm);

    let blocks = byte_len.div_ceil(hash_len);
    let mut okm = Vec::with_capacity(blocks * hash_len);
    let mut prev = Vec::new();
    for counter in 1..=blocks {
        let mut msg = Vec::with_capacity(prev.len() + info.len() + 1);
        msg.extend_from_slice(&prev);
        msg.extend_from_slice(info);
        msg.push(counter as u8);
        prev = hmac_sign(alg, &prk, &msg);
        okm.extend_from_slice(&prev);
    }
    okm.truncate(byte_len);
    Ok(okm)
}

/// RFC 2898 PBKDF2-HMAC.
fn pbkdf2_derive(
    alg: HashAlg,
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    bit_len: usize,
) -> Result<Vec<u8>, &'static str> {
    if iterations == 0 {
        return Err("OperationError: PBKDF2 iterations must be greater than 0");
    }
    if !bit_len.is_multiple_of(8) {
        return Err("OperationError: length must be a multiple of 8 bits");
    }
    let byte_len = bit_len / 8;
    if byte_len == 0 {
        return Ok(Vec::new());
    }
    let hash_len = alg.output_len();
    let blocks = byte_len.div_ceil(hash_len);
    let mut dk = Vec::with_capacity(blocks * hash_len);

    for block_idx in 1..=(blocks as u32) {
        let mut first_input = Vec::with_capacity(salt.len() + 4);
        first_input.extend_from_slice(salt);
        first_input.extend_from_slice(&block_idx.to_be_bytes());
        let mut u = hmac_sign(alg, password, &first_input);
        let mut t = u.clone();
        for _ in 1..iterations {
            u = hmac_sign(alg, password, &u);
            for (acc, byte) in t.iter_mut().zip(u.iter()) {
                *acc ^= *byte;
            }
        }
        dk.extend_from_slice(&t);
    }
    dk.truncate(byte_len);
    Ok(dk)
}

type EcdsaGenerated = (Vec<u8>, Vec<u8>, Vec<u8>);
type Ed25519Generated = (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>);

fn ecdsa_generate(curve: &str) -> Result<EcdsaGenerated, &'static str> {
    match curve {
        "P-256" => {
            let sk = ecdsa::SigningKey::<P256>::generate()
                .map_err(|_| "OperationError: P-256 key generation failed")?;
            let mut pkcs8 = [0u8; 256];
            let pkcs8 = sk
                .to_pkcs8_der(&mut pkcs8)
                .map_err(|_| "OperationError: PKCS8 encode failed")?
                .to_vec();
            let mut spki = [0u8; 256];
            let spki = sk
                .to_spki_der(&mut spki)
                .map_err(|_| "OperationError: SPKI encode failed")?
                .to_vec();
            let raw_pub = spki
                .strip_prefix(P256_SPKI_PREFIX)
                .ok_or("OperationError: unexpected P-256 SPKI format")?
                .to_vec();
            Ok((pkcs8, spki, raw_pub))
        }
        "P-384" => {
            let sk = ecdsa::SigningKey::<P384>::generate()
                .map_err(|_| "OperationError: P-384 key generation failed")?;
            let mut pkcs8 = [0u8; 320];
            let pkcs8 = sk
                .to_pkcs8_der(&mut pkcs8)
                .map_err(|_| "OperationError: PKCS8 encode failed")?
                .to_vec();
            let mut spki = [0u8; 320];
            let spki = sk
                .to_spki_der(&mut spki)
                .map_err(|_| "OperationError: SPKI encode failed")?
                .to_vec();
            let raw_pub = spki
                .strip_prefix(P384_SPKI_PREFIX)
                .ok_or("OperationError: unexpected P-384 SPKI format")?
                .to_vec();
            Ok((pkcs8, spki, raw_pub))
        }
        _ => Err("NotSupportedError: unsupported ECDSA curve"),
    }
}

fn ecdsa_sign(
    curve: &str,
    alg: HashAlg,
    pkcs8: &[u8],
    data: &[u8],
) -> Result<Vec<u8>, &'static str> {
    match curve {
        "P-256" => {
            let sk = ecdsa::SigningKey::<P256>::from_pkcs8_der(pkcs8)
                .map_err(|_| "DataError: invalid P-256 PKCS8 key")?;
            let mut sig = [0u8; 64];
            let out = match alg {
                HashAlg::Sha256 => sk.sign::<Sha256>(&[data], &mut sig),
                HashAlg::Sha384 => sk.sign::<Sha384>(&[data], &mut sig),
                HashAlg::Sha512 => sk.sign::<Sha512>(&[data], &mut sig),
                HashAlg::Sha1 => return Err("NotSupportedError: ECDSA SHA-1 unsupported"),
            }
            .map_err(|_| "OperationError: ECDSA sign failed")?;
            Ok(out.to_vec())
        }
        "P-384" => {
            let sk = ecdsa::SigningKey::<P384>::from_pkcs8_der(pkcs8)
                .map_err(|_| "DataError: invalid P-384 PKCS8 key")?;
            let mut sig = [0u8; 96];
            let out = match alg {
                HashAlg::Sha256 => sk.sign::<Sha256>(&[data], &mut sig),
                HashAlg::Sha384 => sk.sign::<Sha384>(&[data], &mut sig),
                HashAlg::Sha512 => sk.sign::<Sha512>(&[data], &mut sig),
                HashAlg::Sha1 => return Err("NotSupportedError: ECDSA SHA-1 unsupported"),
            }
            .map_err(|_| "OperationError: ECDSA sign failed")?;
            Ok(out.to_vec())
        }
        _ => Err("NotSupportedError: unsupported ECDSA curve"),
    }
}

fn ecdsa_verify(
    curve: &str,
    alg: HashAlg,
    raw_pub: &[u8],
    sig: &[u8],
    data: &[u8],
) -> Result<bool, &'static str> {
    match curve {
        "P-256" => {
            let vk = ecdsa::VerifyingKey::<P256>::from_x962_uncompressed(raw_pub)
                .map_err(|_| "DataError: invalid P-256 public key")?;
            let res = match alg {
                HashAlg::Sha256 => vk.verify::<Sha256>(&[data], sig),
                HashAlg::Sha384 => vk.verify::<Sha384>(&[data], sig),
                HashAlg::Sha512 => vk.verify::<Sha512>(&[data], sig),
                HashAlg::Sha1 => return Err("NotSupportedError: ECDSA SHA-1 unsupported"),
            };
            Ok(res.is_ok())
        }
        "P-384" => {
            let vk = ecdsa::VerifyingKey::<P384>::from_x962_uncompressed(raw_pub)
                .map_err(|_| "DataError: invalid P-384 public key")?;
            let res = match alg {
                HashAlg::Sha256 => vk.verify::<Sha256>(&[data], sig),
                HashAlg::Sha384 => vk.verify::<Sha384>(&[data], sig),
                HashAlg::Sha512 => vk.verify::<Sha512>(&[data], sig),
                HashAlg::Sha1 => return Err("NotSupportedError: ECDSA SHA-1 unsupported"),
            };
            Ok(res.is_ok())
        }
        _ => Err("NotSupportedError: unsupported ECDSA curve"),
    }
}

fn ecdsa_public_from_pkcs8(curve: &str, pkcs8: &[u8]) -> Result<(Vec<u8>, Vec<u8>), &'static str> {
    match curve {
        "P-256" => {
            let sk = ecdsa::SigningKey::<P256>::from_pkcs8_der(pkcs8)
                .map_err(|_| "DataError: invalid P-256 PKCS8 key")?;
            let mut spki = [0u8; 256];
            let spki = sk
                .to_spki_der(&mut spki)
                .map_err(|_| "OperationError: SPKI encode failed")?
                .to_vec();
            let raw_pub = spki
                .strip_prefix(P256_SPKI_PREFIX)
                .ok_or("DataError: unexpected P-256 SPKI")?
                .to_vec();
            Ok((spki, raw_pub))
        }
        "P-384" => {
            let sk = ecdsa::SigningKey::<P384>::from_pkcs8_der(pkcs8)
                .map_err(|_| "DataError: invalid P-384 PKCS8 key")?;
            let mut spki = [0u8; 320];
            let spki = sk
                .to_spki_der(&mut spki)
                .map_err(|_| "OperationError: SPKI encode failed")?
                .to_vec();
            let raw_pub = spki
                .strip_prefix(P384_SPKI_PREFIX)
                .ok_or("DataError: unexpected P-384 SPKI")?
                .to_vec();
            Ok((spki, raw_pub))
        }
        _ => Err("NotSupportedError: unsupported curve"),
    }
}

fn ecdsa_spki_to_raw(curve: &str, spki: &[u8]) -> Result<Vec<u8>, &'static str> {
    match curve {
        "P-256" => {
            let raw = spki
                .strip_prefix(P256_SPKI_PREFIX)
                .ok_or("DataError: invalid P-256 SPKI")?;
            ecdsa::VerifyingKey::<P256>::from_x962_uncompressed(raw)
                .map_err(|_| "DataError: invalid P-256 public key point")?;
            Ok(raw.to_vec())
        }
        "P-384" => {
            let raw = spki
                .strip_prefix(P384_SPKI_PREFIX)
                .ok_or("DataError: invalid P-384 SPKI")?;
            ecdsa::VerifyingKey::<P384>::from_x962_uncompressed(raw)
                .map_err(|_| "DataError: invalid P-384 public key point")?;
            Ok(raw.to_vec())
        }
        _ => Err("NotSupportedError: unsupported curve"),
    }
}

fn ecdsa_raw_to_spki(curve: &str, raw: &[u8]) -> Result<Vec<u8>, &'static str> {
    match curve {
        "P-256" => {
            ecdsa::VerifyingKey::<P256>::from_x962_uncompressed(raw)
                .map_err(|_| "DataError: invalid P-256 public key point")?;
            let mut out = Vec::with_capacity(P256_SPKI_PREFIX.len() + raw.len());
            out.extend_from_slice(P256_SPKI_PREFIX);
            out.extend_from_slice(raw);
            Ok(out)
        }
        "P-384" => {
            ecdsa::VerifyingKey::<P384>::from_x962_uncompressed(raw)
                .map_err(|_| "DataError: invalid P-384 public key point")?;
            let mut out = Vec::with_capacity(P384_SPKI_PREFIX.len() + raw.len());
            out.extend_from_slice(P384_SPKI_PREFIX);
            out.extend_from_slice(raw);
            Ok(out)
        }
        _ => Err("NotSupportedError: unsupported curve"),
    }
}

fn ed25519_generate() -> Result<Ed25519Generated, &'static str> {
    let sk = Ed25519SigningKey::generate().map_err(|_| "OperationError: Ed25519 keygen failed")?;
    let seed = sk.as_seed().to_vec();
    let pub_raw = sk.public_key().as_bytes().to_vec();
    let mut pkcs8 = [0u8; 128];
    let pkcs8 = sk
        .to_pkcs8_der(&mut pkcs8)
        .map_err(|_| "OperationError: Ed25519 PKCS8 encode failed")?
        .to_vec();
    let mut spki = [0u8; 128];
    let spki = sk
        .public_key()
        .to_spki_der(&mut spki)
        .map_err(|_| "OperationError: Ed25519 SPKI encode failed")?
        .to_vec();
    Ok((seed, pkcs8, pub_raw, spki))
}

fn ecdh_generate(curve: &str) -> Result<(Vec<u8>, Vec<u8>), &'static str> {
    match curve {
        "P-256" => {
            let sk = ka_p256::StaticPrivateKey::new_random()
                .map_err(|_| "OperationError: ECDH P-256 keygen failed")?;
            Ok((
                sk.as_bytes().to_vec(),
                sk.public_key_uncompressed().to_vec(),
            ))
        }
        "P-384" => {
            let sk = ka_p384::StaticPrivateKey::new_random()
                .map_err(|_| "OperationError: ECDH P-384 keygen failed")?;
            Ok((
                sk.as_bytes().to_vec(),
                sk.public_key_uncompressed().to_vec(),
            ))
        }
        "X25519" => {
            let sk = ka_x25519::StaticPrivateKey::new_random()
                .map_err(|_| "OperationError: X25519 keygen failed")?;
            Ok((sk.as_bytes().to_vec(), sk.public_key().as_bytes().to_vec()))
        }
        _ => Err("NotSupportedError: unsupported ECDH curve"),
    }
}

fn ecdh_derive(curve: &str, priv_raw: &[u8], peer_pub_raw: &[u8]) -> Result<Vec<u8>, &'static str> {
    match curve {
        "P-256" => {
            let sk = ka_p256::StaticPrivateKey::from_bytes(priv_raw)
                .map_err(|_| "DataError: invalid P-256 private key")?;
            let pk = ka_p256::PublicKey::from_x962_uncompressed(peer_pub_raw)
                .map_err(|_| "DataError: invalid P-256 peer public key")?;
            let shared = sk
                .diffie_hellman(&pk)
                .map_err(|_| "OperationError: P-256 ECDH failed")?;
            Ok(shared.0.to_vec())
        }
        "P-384" => {
            let sk = ka_p384::StaticPrivateKey::from_bytes(priv_raw)
                .map_err(|_| "DataError: invalid P-384 private key")?;
            let pk = ka_p384::PublicKey::from_x962_uncompressed(peer_pub_raw)
                .map_err(|_| "DataError: invalid P-384 peer public key")?;
            let shared = sk
                .diffie_hellman(&pk)
                .map_err(|_| "OperationError: P-384 ECDH failed")?;
            Ok(shared.0.to_vec())
        }
        "X25519" => {
            let sk = ka_x25519::StaticPrivateKey::try_from_slice(priv_raw)
                .map_err(|_| "DataError: invalid X25519 private key")?;
            let pk = ka_x25519::PublicKey::try_from_slice(peer_pub_raw)
                .map_err(|_| "DataError: invalid X25519 peer public key")?;
            let shared = sk
                .diffie_hellman(&pk)
                .map_err(|_| "OperationError: X25519 failed")?;
            Ok(shared.as_bytes().to_vec())
        }
        _ => Err("NotSupportedError: unsupported ECDH curve"),
    }
}

fn read_bytes(value: &JsValue, context: &mut Context) -> JsResult<Vec<u8>> {
    if let Some(obj) = value.as_object() {
        if let Ok(arr) = JsTypedArray::from_object(obj.clone()) {
            if let Some(bytes) = arr.with_bytes(<[u8]>::to_vec) {
                return Ok(bytes);
            }
            let len = arr.length(context)?;
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                let b = arr.at(i as i64, context)?.to_u32(context)? as u8;
                out.push(b);
            }
            return Ok(out);
        }
        if let Ok(ab) = JsArrayBuffer::from_object(obj.clone()) {
            let data = ab.data();
            return Ok(data.as_deref().unwrap_or(&[]).to_vec());
        }
    }
    Err(JsNativeError::typ()
        .with_message("expected Uint8Array or ArrayBuffer")
        .into())
}

fn to_uint8_array(bytes: &[u8], context: &mut Context) -> JsResult<JsValue> {
    let block = AlignedVec::from_slice(64, bytes);
    let ab = JsArrayBuffer::from_byte_block(block, context)?;
    let arr = JsUint8Array::from_array_buffer(ab, context)?;
    Ok(arr.into())
}

fn crypto_err(msg: &'static str) -> JsError {
    JsNativeError::error().with_message(msg).into()
}

fn add_fn(
    target: &JsObject,
    name: &str,
    length: usize,
    func: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
    context: &mut Context,
) -> JsResult<()> {
    let built = FunctionObjectBuilder::new(context.realm(), NativeFunction::from_fn_ptr(func))
        .name(js_string!(name))
        .length(length)
        .build();
    target.set(js_string!(name), built, false, context)?;
    Ok(())
}

const CRYPTO_SCRIPT: &str = concat!(
    "(function(nativeCrypto, add) { \"use strict\";\n",
    include_str!("web/crypto.js"),
    "\n})",
);

/// Exposes a lazy loader on `__crust_tools.crypto` so pages and workers that
/// never touch `crypto.subtle` pay zero JS or native-object setup cost.
pub fn add_to(tools: &JsObject, context: &mut Context) -> JsResult<()> {
    let loader = NativeFunction::from_copy_closure(|_, _, ctx| build_crypto_tools(ctx));
    let loader = FunctionObjectBuilder::new(context.realm(), loader)
        .name(js_string!("crypto"))
        .build();
    tools.set(js_string!("crypto"), loader, false, context)?;
    Ok(())
}

fn build_crypto_tools(context: &mut Context) -> JsResult<JsValue> {
    let obj = JsObject::with_null_proto();

    add_fn(
        &obj,
        "digest",
        2,
        |_this, args, ctx| {
            let name = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let alg = HashAlg::parse(&name).map_err(crypto_err)?;
            let data = read_bytes(args.get_or_undefined(1), ctx)?;
            to_uint8_array(&digest(alg, &data), ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "hmacSign",
        3,
        |_this, args, ctx| {
            let name = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let alg = HashAlg::parse(&name).map_err(crypto_err)?;
            let key = read_bytes(args.get_or_undefined(1), ctx)?;
            let data = read_bytes(args.get_or_undefined(2), ctx)?;
            to_uint8_array(&hmac_sign(alg, &key, &data), ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "hmacVerify",
        4,
        |_this, args, ctx| {
            let name = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let alg = HashAlg::parse(&name).map_err(crypto_err)?;
            let key = read_bytes(args.get_or_undefined(1), ctx)?;
            let sig = read_bytes(args.get_or_undefined(2), ctx)?;
            let data = read_bytes(args.get_or_undefined(3), ctx)?;
            let expected = hmac_sign(alg, &key, &data);
            Ok(JsValue::from(ct_eq(&expected, &sig)))
        },
        context,
    )?;

    add_fn(
        &obj,
        "aesGcmEncrypt",
        5,
        |_this, args, ctx| {
            let key = read_bytes(args.get_or_undefined(0), ctx)?;
            let iv = read_bytes(args.get_or_undefined(1), ctx)?;
            let aad = read_bytes(args.get_or_undefined(2), ctx)?;
            let plain = read_bytes(args.get_or_undefined(3), ctx)?;
            let tag_bits = args.get_or_undefined(4).to_u32(ctx)? as usize;
            let out = aes_gcm_encrypt(&key, &iv, &aad, &plain, tag_bits).map_err(crypto_err)?;
            to_uint8_array(&out, ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "aesGcmDecrypt",
        5,
        |_this, args, ctx| {
            let key = read_bytes(args.get_or_undefined(0), ctx)?;
            let iv = read_bytes(args.get_or_undefined(1), ctx)?;
            let aad = read_bytes(args.get_or_undefined(2), ctx)?;
            let cipher = read_bytes(args.get_or_undefined(3), ctx)?;
            let tag_bits = args.get_or_undefined(4).to_u32(ctx)? as usize;
            let out = aes_gcm_decrypt(&key, &iv, &aad, &cipher, tag_bits).map_err(crypto_err)?;
            to_uint8_array(&out, ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "hkdfDerive",
        5,
        |_this, args, ctx| {
            let name = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let alg = HashAlg::parse(&name).map_err(crypto_err)?;
            let ikm = read_bytes(args.get_or_undefined(1), ctx)?;
            let salt = read_bytes(args.get_or_undefined(2), ctx)?;
            let info = read_bytes(args.get_or_undefined(3), ctx)?;
            let bits = args.get_or_undefined(4).to_u32(ctx)? as usize;
            let out = hkdf_derive(alg, &ikm, &salt, &info, bits).map_err(crypto_err)?;
            to_uint8_array(&out, ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "pbkdf2Derive",
        5,
        |_this, args, ctx| {
            let name = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let alg = HashAlg::parse(&name).map_err(crypto_err)?;
            let pass = read_bytes(args.get_or_undefined(1), ctx)?;
            let salt = read_bytes(args.get_or_undefined(2), ctx)?;
            let iters = args.get_or_undefined(3).to_u32(ctx)?;
            let bits = args.get_or_undefined(4).to_u32(ctx)? as usize;
            let out = pbkdf2_derive(alg, &pass, &salt, iters, bits).map_err(crypto_err)?;
            to_uint8_array(&out, ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "ecdsaGenerate",
        1,
        |_this, args, ctx| {
            let curve = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let (pkcs8, spki, raw_pub) = ecdsa_generate(&curve).map_err(crypto_err)?;
            let res = JsObject::with_null_proto();
            res.set(
                js_string!("pkcs8"),
                to_uint8_array(&pkcs8, ctx)?,
                false,
                ctx,
            )?;
            res.set(js_string!("spki"), to_uint8_array(&spki, ctx)?, false, ctx)?;
            res.set(
                js_string!("rawPub"),
                to_uint8_array(&raw_pub, ctx)?,
                false,
                ctx,
            )?;
            Ok(res.into())
        },
        context,
    )?;

    add_fn(
        &obj,
        "ecdsaSign",
        4,
        |_this, args, ctx| {
            let curve = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let hash = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_escaped();
            let alg = HashAlg::parse(&hash).map_err(crypto_err)?;
            let pkcs8 = read_bytes(args.get_or_undefined(2), ctx)?;
            let data = read_bytes(args.get_or_undefined(3), ctx)?;
            let sig = ecdsa_sign(&curve, alg, &pkcs8, &data).map_err(crypto_err)?;
            to_uint8_array(&sig, ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "ecdsaVerify",
        5,
        |_this, args, ctx| {
            let curve = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let hash = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_escaped();
            let alg = HashAlg::parse(&hash).map_err(crypto_err)?;
            let raw_pub = read_bytes(args.get_or_undefined(2), ctx)?;
            let sig = read_bytes(args.get_or_undefined(3), ctx)?;
            let data = read_bytes(args.get_or_undefined(4), ctx)?;
            let ok = ecdsa_verify(&curve, alg, &raw_pub, &sig, &data).map_err(crypto_err)?;
            Ok(JsValue::from(ok))
        },
        context,
    )?;

    add_fn(
        &obj,
        "ecdsaPublicFromPkcs8",
        2,
        |_this, args, ctx| {
            let curve = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let pkcs8 = read_bytes(args.get_or_undefined(1), ctx)?;
            let (spki, raw_pub) = ecdsa_public_from_pkcs8(&curve, &pkcs8).map_err(crypto_err)?;
            let res = JsObject::with_null_proto();
            res.set(js_string!("spki"), to_uint8_array(&spki, ctx)?, false, ctx)?;
            res.set(
                js_string!("rawPub"),
                to_uint8_array(&raw_pub, ctx)?,
                false,
                ctx,
            )?;
            Ok(res.into())
        },
        context,
    )?;

    add_fn(
        &obj,
        "ecdsaSpkiToRaw",
        2,
        |_this, args, ctx| {
            let curve = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let spki = read_bytes(args.get_or_undefined(1), ctx)?;
            let raw = ecdsa_spki_to_raw(&curve, &spki).map_err(crypto_err)?;
            to_uint8_array(&raw, ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "ecdsaRawToSpki",
        2,
        |_this, args, ctx| {
            let curve = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let raw = read_bytes(args.get_or_undefined(1), ctx)?;
            let spki = ecdsa_raw_to_spki(&curve, &raw).map_err(crypto_err)?;
            to_uint8_array(&spki, ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "ed25519Generate",
        0,
        |_this, _args, ctx| {
            let (seed, pkcs8, raw_pub, spki) = ed25519_generate().map_err(crypto_err)?;
            let res = JsObject::with_null_proto();
            res.set(js_string!("seed"), to_uint8_array(&seed, ctx)?, false, ctx)?;
            res.set(
                js_string!("pkcs8"),
                to_uint8_array(&pkcs8, ctx)?,
                false,
                ctx,
            )?;
            res.set(
                js_string!("rawPub"),
                to_uint8_array(&raw_pub, ctx)?,
                false,
                ctx,
            )?;
            res.set(js_string!("spki"), to_uint8_array(&spki, ctx)?, false, ctx)?;
            Ok(res.into())
        },
        context,
    )?;

    add_fn(
        &obj,
        "ed25519ImportPkcs8",
        1,
        |_this, args, ctx| {
            let der = read_bytes(args.get_or_undefined(0), ctx)?;
            let sk = Ed25519SigningKey::from_pkcs8_der(&der)
                .map_err(|_| crypto_err("DataError: invalid Ed25519 PKCS8 key"))?;
            let res = JsObject::with_null_proto();
            res.set(
                js_string!("seed"),
                to_uint8_array(&sk.as_seed(), ctx)?,
                false,
                ctx,
            )?;
            res.set(
                js_string!("rawPub"),
                to_uint8_array(&sk.public_key().as_bytes(), ctx)?,
                false,
                ctx,
            )?;
            Ok(res.into())
        },
        context,
    )?;

    add_fn(
        &obj,
        "ed25519ImportSpki",
        1,
        |_this, args, ctx| {
            let der = read_bytes(args.get_or_undefined(0), ctx)?;
            let vk = Ed25519VerifyingKey::from_spki_der(&der)
                .map_err(|_| crypto_err("DataError: invalid Ed25519 SPKI key"))?;
            to_uint8_array(&vk.as_bytes(), ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "ed25519RawToSpki",
        1,
        |_this, args, ctx| {
            let raw = read_bytes(args.get_or_undefined(0), ctx)?;
            let vk = Ed25519VerifyingKey::from_bytes(&raw)
                .map_err(|_| crypto_err("DataError: invalid Ed25519 raw public key"))?;
            let mut spki = [0u8; 128];
            let out = vk
                .to_spki_der(&mut spki)
                .map_err(|_| crypto_err("OperationError: Ed25519 SPKI encode failed"))?;
            to_uint8_array(out, ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "ed25519Sign",
        2,
        |_this, args, ctx| {
            let seed = read_bytes(args.get_or_undefined(0), ctx)?;
            let data = read_bytes(args.get_or_undefined(1), ctx)?;
            let sk = Ed25519SigningKey::from_bytes(&seed)
                .map_err(|_| crypto_err("DataError: invalid Ed25519 seed"))?;
            to_uint8_array(&sk.sign(&data), ctx)
        },
        context,
    )?;

    add_fn(
        &obj,
        "ed25519Verify",
        3,
        |_this, args, ctx| {
            let raw_pub = read_bytes(args.get_or_undefined(0), ctx)?;
            let sig = read_bytes(args.get_or_undefined(1), ctx)?;
            let data = read_bytes(args.get_or_undefined(2), ctx)?;
            let vk = Ed25519VerifyingKey::from_bytes(&raw_pub)
                .map_err(|_| crypto_err("DataError: invalid Ed25519 public key"))?;
            Ok(JsValue::from(vk.verify(&sig, &data).is_ok()))
        },
        context,
    )?;

    add_fn(
        &obj,
        "ecdhGenerate",
        1,
        |_this, args, ctx| {
            let curve = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let (priv_raw, pub_raw) = ecdh_generate(&curve).map_err(crypto_err)?;
            let res = JsObject::with_null_proto();
            res.set(
                js_string!("privRaw"),
                to_uint8_array(&priv_raw, ctx)?,
                false,
                ctx,
            )?;
            res.set(
                js_string!("pubRaw"),
                to_uint8_array(&pub_raw, ctx)?,
                false,
                ctx,
            )?;
            Ok(res.into())
        },
        context,
    )?;

    add_fn(
        &obj,
        "ecdhDerive",
        3,
        |_this, args, ctx| {
            let curve = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            let priv_raw = read_bytes(args.get_or_undefined(1), ctx)?;
            let peer_pub = read_bytes(args.get_or_undefined(2), ctx)?;
            let secret = ecdh_derive(&curve, &priv_raw, &peer_pub).map_err(crypto_err)?;
            to_uint8_array(&secret, ctx)
        },
        context,
    )?;

    let script = context.eval(Source::from_bytes(CRYPTO_SCRIPT))?;
    obj.set(js_string!("script"), script, false, context)?;
    Ok(obj.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha_digests_match_nist_vectors() {
        assert_eq!(
            hex(&digest(HashAlg::Sha1, b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&digest(HashAlg::Sha256, b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&digest(HashAlg::Sha384, b"abc")),
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7"
        );
        assert_eq!(
            hex(&digest(HashAlg::Sha512, b"abc")),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
    }

    #[test]
    fn hmac_aes_gcm_hkdf_pbkdf2_match_rfc_vectors() {
        // RFC 4231 Test Case 2 (HMAC-SHA256)
        let mac = hmac_sign(HashAlg::Sha256, b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex(&mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );

        // RFC 5869 Test Case 1 (HKDF-SHA256)
        let ikm = [0x0bu8; 22];
        let salt = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c,
        ];
        let info = [0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9];
        let okm = hkdf_derive(HashAlg::Sha256, &ikm, &salt, &info, 42 * 8).unwrap();
        assert_eq!(
            hex(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );

        // RFC 6070 Test Case 1 (PBKDF2-HMAC-SHA1, 1 iteration)
        let dk = pbkdf2_derive(HashAlg::Sha1, b"password", b"salt", 1, 160).unwrap();
        assert_eq!(hex(&dk), "0c60c80f961f0e71f3a9b524af6012062fe037a6");

        // AES-256-GCM round-trip + tamper detection
        let key = [0x42u8; 32];
        let iv = [0x11u8; 12];
        let aad = b"header";
        let ct = aes_gcm_encrypt(&key, &iv, aad, b"hello crust", 128).unwrap();
        let pt = aes_gcm_decrypt(&key, &iv, aad, &ct, 128).unwrap();
        assert_eq!(pt, b"hello crust");
        let mut tampered = ct.clone();
        tampered[0] ^= 1;
        assert!(aes_gcm_decrypt(&key, &iv, aad, &tampered, 128).is_err());
    }

    #[test]
    fn ecdsa_ed25519_and_ecdh_round_trip() {
        for curve in ["P-256", "P-384"] {
            let (pkcs8, spki, raw_pub) = ecdsa_generate(curve).unwrap();
            assert_eq!(ecdsa_spki_to_raw(curve, &spki).unwrap(), raw_pub);
            let sig = ecdsa_sign(curve, HashAlg::Sha256, &pkcs8, b"crust msg").unwrap();
            assert!(ecdsa_verify(curve, HashAlg::Sha256, &raw_pub, &sig, b"crust msg").unwrap());
            assert!(!ecdsa_verify(curve, HashAlg::Sha256, &raw_pub, &sig, b"other").unwrap());
        }

        let (seed, _pkcs8, pub_raw, spki) = ed25519_generate().unwrap();
        let vk = Ed25519VerifyingKey::from_spki_der(&spki).unwrap();
        assert_eq!(vk.as_bytes().as_slice(), pub_raw.as_slice());
        let sk = Ed25519SigningKey::from_bytes(&seed).unwrap();
        let sig = sk.sign(b"ed25519 test");
        assert!(vk.verify(&sig, b"ed25519 test").is_ok());

        for curve in ["P-256", "P-384", "X25519"] {
            let (a_priv, a_pub) = ecdh_generate(curve).unwrap();
            let (b_priv, b_pub) = ecdh_generate(curve).unwrap();
            let s1 = ecdh_derive(curve, &a_priv, &b_pub).unwrap();
            let s2 = ecdh_derive(curve, &b_priv, &a_pub).unwrap();
            assert_eq!(s1, s2);
        }
    }
}
