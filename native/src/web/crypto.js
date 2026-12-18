    // --- Web Crypto (`crypto.subtle`) ----------------------------------------
    const nativeCrypto = tools?.crypto;
    if (nativeCrypto && globalThis.crypto && !globalThis.crypto.subtle) {
        const keyData = new WeakMap();
        class CryptoKey {
            constructor(type, extractable, algorithm, usages, material) {
                Object.defineProperties(this, {
                    type: { value: type, enumerable: true },
                    extractable: { value: Boolean(extractable), enumerable: true },
                    algorithm: { value: Object.freeze({ ...algorithm }), enumerable: true },
                    usages: { value: Object.freeze([...usages]), enumerable: true },
                });
                keyData.set(this, material);
            }
        }
        add("CryptoKey", CryptoKey);

        const toBytes = (input) => {
            if (input instanceof ArrayBuffer) return new Uint8Array(input);
            if (ArrayBuffer.isView(input)) return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
            throw new TypeError("Expected an ArrayBuffer or TypedArray");
        };
        const toBuf = (u8) => u8.buffer.slice(u8.byteOffset, u8.byteOffset + u8.byteLength);
        const normAlg = (alg) => (typeof alg === "string" ? { name: alg } : { ...(alg ?? {}) });
        const hashName = (alg) => {
            const h = normAlg(alg).name;
            if (!h) throw new DOMException("Missing hash algorithm", "NotSupportedError");
            return String(h).toUpperCase();
        };
        const toB64Url = (u8) => {
            let bin = "";
            for (let i = 0; i < u8.length; i++) bin += String.fromCharCode(u8[i]);
            return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
        };
        const fromB64Url = (s) => {
            const pad = s.length % 4 ? "=".repeat(4 - (s.length % 4)) : "";
            const bin = atob(String(s).replace(/-/g, "+").replace(/_/g, "/") + pad);
            const out = new Uint8Array(bin.length);
            for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
            return out;
        };
        const wrapErr = (err) => {
            if (err instanceof DOMException) return err;
            const msg = String(err?.message ?? err);
            for (const name of ["NotSupportedError", "InvalidAccessError", "DataError", "OperationError"]) {
                if (msg.startsWith(name + ":")) return new DOMException(msg.slice(name.length + 1).trim(), name);
            }
            return new DOMException(msg, "OperationError");
        };
        const requireUsage = (key, usage) => {
            if (!keyData.has(key)) throw new TypeError("Expected a CryptoKey");
            if (!key.usages.includes(usage)) throw new DOMException(`Key does not allow ${usage}`, "InvalidAccessError");
            return keyData.get(key);
        };
        const jwkHashAlg = (h) => ({ "SHA-1": "HS1", "SHA-256": "HS256", "SHA-384": "HS384", "SHA-512": "HS512" }[h] ?? h);
        const jwkAesAlg = (bits) => (bits === 128 ? "A128GCM" : bits === 256 ? "A256GCM" : undefined);

        const subtle = {
            async digest(algorithm, data) {
                try {
                    const name = hashName(algorithm);
                    return toBuf(nativeCrypto.digest(name, toBytes(data)));
                } catch (e) { throw wrapErr(e); }
            },

            async generateKey(algorithm, extractable, keyUsages) {
                try {
                    const alg = normAlg(algorithm);
                    const name = String(alg.name || "").toUpperCase();
                    const usages = [...new Set(keyUsages ?? [])];
                    if (name === "AES-GCM") {
                        const length = Number(alg.length);
                        if (length !== 128 && length !== 256) throw new DOMException("AES-GCM supports 128 or 256 bit keys", "OperationError");
                        const raw = crypto.getRandomValues(new Uint8Array(length / 8));
                        return new CryptoKey("secret", extractable, { name: "AES-GCM", length }, usages, { kind: "raw", raw });
                    }
                    if (name === "HMAC") {
                        const h = hashName(alg.hash);
                        const defaultBits = { "SHA-1": 512, "SHA-256": 512, "SHA-384": 1024, "SHA-512": 1024 }[h] ?? 512;
                        const length = alg.length ? Number(alg.length) : defaultBits;
                        const raw = crypto.getRandomValues(new Uint8Array(Math.ceil(length / 8)));
                        return new CryptoKey("secret", extractable, { name: "HMAC", hash: { name: h }, length }, usages, { kind: "raw", raw });
                    }
                    if (name === "ECDSA") {
                        const curve = String(alg.namedCurve || "");
                        const kp = nativeCrypto.ecdsaGenerate(curve);
                        const pubUsages = usages.filter((u) => u === "verify");
                        const privUsages = usages.filter((u) => u === "sign");
                        return {
                            publicKey: new CryptoKey("public", true, { name: "ECDSA", namedCurve: curve }, pubUsages, { kind: "ecdsa-pub", rawPub: kp.rawPub, spki: kp.spki }),
                            privateKey: new CryptoKey("private", extractable, { name: "ECDSA", namedCurve: curve }, privUsages, { kind: "ecdsa-priv", pkcs8: kp.pkcs8, rawPub: kp.rawPub }),
                        };
                    }
                    if (name === "ED25519") {
                        const kp = nativeCrypto.ed25519Generate();
                        const pubUsages = usages.filter((u) => u === "verify");
                        const privUsages = usages.filter((u) => u === "sign");
                        return {
                            publicKey: new CryptoKey("public", true, { name: "Ed25519" }, pubUsages, { kind: "ed25519-pub", rawPub: kp.rawPub, spki: kp.spki }),
                            privateKey: new CryptoKey("private", extractable, { name: "Ed25519" }, privUsages, { kind: "ed25519-priv", seed: kp.seed, pkcs8: kp.pkcs8, rawPub: kp.rawPub }),
                        };
                    }
                    if (name === "ECDH" || name === "X25519") {
                        const curve = name === "X25519" ? "X25519" : String(alg.namedCurve || "");
                        const kp = nativeCrypto.ecdhGenerate(curve);
                        const keyAlg = name === "X25519" ? { name: "X25519" } : { name: "ECDH", namedCurve: curve };
                        const privUsages = usages.filter((u) => u === "deriveKey" || u === "deriveBits");
                        return {
                            publicKey: new CryptoKey("public", true, keyAlg, [], { kind: "ecdh-pub", curve, rawPub: kp.pubRaw }),
                            privateKey: new CryptoKey("private", extractable, keyAlg, privUsages, { kind: "ecdh-priv", curve, privRaw: kp.privRaw, rawPub: kp.pubRaw }),
                        };
                    }
                    throw new DOMException(`Unsupported generateKey algorithm: ${alg.name}`, "NotSupportedError");
                } catch (e) { throw wrapErr(e); }
            },

            async importKey(format, rawData, algorithm, extractable, keyUsages) {
                try {
                    const fmt = String(format).toLowerCase();
                    const alg = normAlg(algorithm);
                    const name = String(alg.name || "").toUpperCase();
                    const usages = [...new Set(keyUsages ?? [])];

                    if (name === "AES-GCM") {
                        const raw = fmt === "raw" ? toBytes(rawData).slice() : fmt === "jwk" ? fromB64Url(rawData.k) : null;
                        if (!raw) throw new DOMException(`Unsupported format ${format}`, "NotSupportedError");
                        if (raw.length !== 16 && raw.length !== 32) throw new DOMException("AES-GCM key must be 128 or 256 bits", "DataError");
                        return new CryptoKey("secret", extractable, { name: "AES-GCM", length: raw.length * 8 }, usages, { kind: "raw", raw });
                    }
                    if (name === "HMAC") {
                        const h = hashName(alg.hash);
                        const raw = fmt === "raw" ? toBytes(rawData).slice() : fmt === "jwk" ? fromB64Url(rawData.k) : null;
                        if (!raw || raw.length === 0) throw new DOMException("Invalid HMAC key data", "DataError");
                        return new CryptoKey("secret", extractable, { name: "HMAC", hash: { name: h }, length: raw.length * 8 }, usages, { kind: "raw", raw });
                    }
                    if (name === "HKDF" || name === "PBKDF2") {
                        if (fmt !== "raw") throw new DOMException(`${name} only supports raw import`, "NotSupportedError");
                        if (extractable) throw new DOMException(`${name} keys cannot be extractable`, "SyntaxError");
                        return new CryptoKey("secret", false, { name }, usages, { kind: "raw", raw: toBytes(rawData).slice() });
                    }
                    if (name === "ECDSA") {
                        const curve = String(alg.namedCurve || "");
                        if (fmt === "raw") {
                            const rawPub = toBytes(rawData).slice();
                            const spki = nativeCrypto.ecdsaRawToSpki(curve, rawPub);
                            return new CryptoKey("public", extractable, { name: "ECDSA", namedCurve: curve }, usages, { kind: "ecdsa-pub", rawPub, spki });
                        }
                        if (fmt === "spki") {
                            const spki = toBytes(rawData).slice();
                            const rawPub = nativeCrypto.ecdsaSpkiToRaw(curve, spki);
                            return new CryptoKey("public", extractable, { name: "ECDSA", namedCurve: curve }, usages, { kind: "ecdsa-pub", rawPub, spki });
                        }
                        if (fmt === "pkcs8") {
                            const pkcs8 = toBytes(rawData).slice();
                            const derived = nativeCrypto.ecdsaPublicFromPkcs8(curve, pkcs8);
                            return new CryptoKey("private", extractable, { name: "ECDSA", namedCurve: curve }, usages, { kind: "ecdsa-priv", pkcs8, rawPub: derived.rawPub });
                        }
                        if (fmt === "jwk") {
                            const x = fromB64Url(rawData.x);
                            const y = fromB64Url(rawData.y);
                            const rawPub = new Uint8Array(1 + x.length + y.length);
                            rawPub[0] = 4;
                            rawPub.set(x, 1);
                            rawPub.set(y, 1 + x.length);
                            const spki = nativeCrypto.ecdsaRawToSpki(curve, rawPub);
                            return new CryptoKey("public", extractable, { name: "ECDSA", namedCurve: curve }, usages, { kind: "ecdsa-pub", rawPub, spki });
                        }
                    }
                    if (name === "ED25519") {
                        if (fmt === "raw") {
                            const rawPub = toBytes(rawData).slice();
                            const spki = nativeCrypto.ed25519RawToSpki(rawPub);
                            return new CryptoKey("public", extractable, { name: "Ed25519" }, usages, { kind: "ed25519-pub", rawPub, spki });
                        }
                        if (fmt === "spki") {
                            const spki = toBytes(rawData).slice();
                            const rawPub = nativeCrypto.ed25519ImportSpki(spki);
                            return new CryptoKey("public", extractable, { name: "Ed25519" }, usages, { kind: "ed25519-pub", rawPub, spki });
                        }
                        if (fmt === "pkcs8") {
                            const pkcs8 = toBytes(rawData).slice();
                            const info = nativeCrypto.ed25519ImportPkcs8(pkcs8);
                            return new CryptoKey("private", extractable, { name: "Ed25519" }, usages, { kind: "ed25519-priv", seed: info.seed, pkcs8, rawPub: info.rawPub });
                        }
                        if (fmt === "jwk") {
                            const rawPub = fromB64Url(rawData.x);
                            const spki = nativeCrypto.ed25519RawToSpki(rawPub);
                            return new CryptoKey("public", extractable, { name: "Ed25519" }, usages, { kind: "ed25519-pub", rawPub, spki });
                        }
                    }
                    if (name === "ECDH" || name === "X25519") {
                        const curve = name === "X25519" ? "X25519" : String(alg.namedCurve || "");
                        const keyAlg = name === "X25519" ? { name: "X25519" } : { name: "ECDH", namedCurve: curve };
                        if (fmt === "raw") {
                            const rawPub = toBytes(rawData).slice();
                            return new CryptoKey("public", extractable, keyAlg, usages, { kind: "ecdh-pub", curve, rawPub });
                        }
                    }
                    throw new DOMException(`Unsupported importKey (${format}, ${alg.name})`, "NotSupportedError");
                } catch (e) { throw wrapErr(e); }
            },

            async exportKey(format, key) {
                try {
                    if (!keyData.has(key)) throw new TypeError("Expected a CryptoKey");
                    if (!key.extractable) throw new DOMException("Key is not extractable", "InvalidAccessError");
                    const fmt = String(format).toLowerCase();
                    const mat = keyData.get(key);

                    if (mat.kind === "raw") {
                        if (fmt === "raw") return toBuf(mat.raw);
                        if (fmt === "jwk") {
                            const jwk = { kty: "oct", k: toB64Url(mat.raw), ext: true, key_ops: [...key.usages] };
                            if (key.algorithm.name === "HMAC") jwk.alg = jwkHashAlg(key.algorithm.hash.name);
                            if (key.algorithm.name === "AES-GCM") jwk.alg = jwkAesAlg(key.algorithm.length);
                            return jwk;
                        }
                    }
                    if (mat.kind === "ecdsa-pub") {
                        if (fmt === "raw") return toBuf(mat.rawPub);
                        if (fmt === "spki") return toBuf(mat.spki);
                        if (fmt === "jwk") {
                            const coordLen = (mat.rawPub.length - 1) / 2;
                            return {
                                kty: "EC",
                                crv: key.algorithm.namedCurve,
                                x: toB64Url(mat.rawPub.subarray(1, 1 + coordLen)),
                                y: toB64Url(mat.rawPub.subarray(1 + coordLen)),
                                ext: true,
                                key_ops: [...key.usages],
                            };
                        }
                    }
                    if (mat.kind === "ecdsa-priv" && fmt === "pkcs8") return toBuf(mat.pkcs8);
                    if (mat.kind === "ed25519-pub") {
                        if (fmt === "raw") return toBuf(mat.rawPub);
                        if (fmt === "spki") return toBuf(mat.spki);
                        if (fmt === "jwk") return { kty: "OKP", crv: "Ed25519", x: toB64Url(mat.rawPub), ext: true, key_ops: [...key.usages] };
                    }
                    if (mat.kind === "ed25519-priv" && fmt === "pkcs8") return toBuf(mat.pkcs8);
                    if (mat.kind === "ecdh-pub" && fmt === "raw") return toBuf(mat.rawPub);
                    throw new DOMException(`Unsupported exportKey format ${format}`, "NotSupportedError");
                } catch (e) { throw wrapErr(e); }
            },

            async encrypt(algorithm, key, data) {
                try {
                    const mat = requireUsage(key, "encrypt");
                    const alg = normAlg(algorithm);
                    if (String(alg.name).toUpperCase() !== "AES-GCM" || key.algorithm.name !== "AES-GCM") {
                        throw new DOMException("Only AES-GCM encryption is supported", "NotSupportedError");
                    }
                    const iv = toBytes(alg.iv);
                    const aad = alg.additionalData ? toBytes(alg.additionalData) : new Uint8Array(0);
                    const tagBits = alg.tagLength === undefined ? 128 : Number(alg.tagLength);
                    return toBuf(nativeCrypto.aesGcmEncrypt(mat.raw, iv, aad, toBytes(data), tagBits));
                } catch (e) { throw wrapErr(e); }
            },

            async decrypt(algorithm, key, data) {
                try {
                    const mat = requireUsage(key, "decrypt");
                    const alg = normAlg(algorithm);
                    if (String(alg.name).toUpperCase() !== "AES-GCM" || key.algorithm.name !== "AES-GCM") {
                        throw new DOMException("Only AES-GCM decryption is supported", "NotSupportedError");
                    }
                    const iv = toBytes(alg.iv);
                    const aad = alg.additionalData ? toBytes(alg.additionalData) : new Uint8Array(0);
                    const tagBits = alg.tagLength === undefined ? 128 : Number(alg.tagLength);
                    return toBuf(nativeCrypto.aesGcmDecrypt(mat.raw, iv, aad, toBytes(data), tagBits));
                } catch (e) { throw wrapErr(e); }
            },

            async sign(algorithm, key, data) {
                try {
                    const mat = requireUsage(key, "sign");
                    const alg = normAlg(algorithm);
                    const name = String(alg.name).toUpperCase();
                    const bytes = toBytes(data);
                    if (name === "HMAC") return toBuf(nativeCrypto.hmacSign(key.algorithm.hash.name, mat.raw, bytes));
                    if (name === "ECDSA") return toBuf(nativeCrypto.ecdsaSign(key.algorithm.namedCurve, hashName(alg.hash), mat.pkcs8, bytes));
                    if (name === "ED25519") return toBuf(nativeCrypto.ed25519Sign(mat.seed, bytes));
                    throw new DOMException(`Unsupported sign algorithm: ${alg.name}`, "NotSupportedError");
                } catch (e) { throw wrapErr(e); }
            },

            async verify(algorithm, key, signature, data) {
                try {
                    const mat = requireUsage(key, "verify");
                    const alg = normAlg(algorithm);
                    const name = String(alg.name).toUpperCase();
                    const sig = toBytes(signature);
                    const bytes = toBytes(data);
                    if (name === "HMAC") return nativeCrypto.hmacVerify(key.algorithm.hash.name, mat.raw, sig, bytes);
                    if (name === "ECDSA") return nativeCrypto.ecdsaVerify(key.algorithm.namedCurve, hashName(alg.hash), mat.rawPub, sig, bytes);
                    if (name === "ED25519") return nativeCrypto.ed25519Verify(mat.rawPub, sig, bytes);
                    throw new DOMException(`Unsupported verify algorithm: ${alg.name}`, "NotSupportedError");
                } catch (e) { throw wrapErr(e); }
            },

            async deriveBits(algorithm, baseKey, length) {
                try {
                    const mat = requireUsage(baseKey, "deriveBits");
                    const alg = normAlg(algorithm);
                    const name = String(alg.name).toUpperCase();
                    const bits = length === null || length === undefined ? null : Number(length);
                    if (name === "HKDF") {
                        return toBuf(nativeCrypto.hkdfDerive(hashName(alg.hash), mat.raw, toBytes(alg.salt), toBytes(alg.info), bits));
                    }
                    if (name === "PBKDF2") {
                        return toBuf(nativeCrypto.pbkdf2Derive(hashName(alg.hash), mat.raw, toBytes(alg.salt), Number(alg.iterations), bits));
                    }
                    if (name === "ECDH" || name === "X25519") {
                        const peer = keyData.get(alg.public);
                        if (!peer || peer.kind !== "ecdh-pub") throw new DOMException("Expected peer ECDH public key", "InvalidAccessError");
                        const full = nativeCrypto.ecdhDerive(mat.curve, mat.privRaw, peer.rawPub);
                        if (bits === null) return toBuf(full);
                        if (bits % 8 !== 0 || bits / 8 > full.length) throw new DOMException("Invalid deriveBits length", "OperationError");
                        return toBuf(full.subarray(0, bits / 8));
                    }
                    throw new DOMException(`Unsupported deriveBits algorithm: ${alg.name}`, "NotSupportedError");
                } catch (e) { throw wrapErr(e); }
            },

            async deriveKey(algorithm, baseKey, derivedKeyType, extractable, keyUsages) {
                try {
                    const mat = requireUsage(baseKey, "deriveKey");
                    const alg = normAlg(algorithm);
                    const target = normAlg(derivedKeyType);
                    const tName = String(target.name).toUpperCase();
                    let bitLen = target.length ? Number(target.length) : null;
                    if (!bitLen && tName === "HMAC") {
                        const h = hashName(target.hash);
                        bitLen = { "SHA-1": 512, "SHA-256": 512, "SHA-384": 1024, "SHA-512": 1024 }[h] ?? 512;
                    }
                    // Derive raw bytes using the same primitives (without requiring 'deriveBits' usage).
                    const name = String(alg.name).toUpperCase();
                    let raw;
                    if (name === "HKDF") raw = nativeCrypto.hkdfDerive(hashName(alg.hash), mat.raw, toBytes(alg.salt), toBytes(alg.info), bitLen);
                    else if (name === "PBKDF2") raw = nativeCrypto.pbkdf2Derive(hashName(alg.hash), mat.raw, toBytes(alg.salt), Number(alg.iterations), bitLen);
                    else if (name === "ECDH" || name === "X25519") {
                        const peer = keyData.get(alg.public);
                        if (!peer || peer.kind !== "ecdh-pub") throw new DOMException("Expected peer ECDH public key", "InvalidAccessError");
                        const full = nativeCrypto.ecdhDerive(mat.curve, mat.privRaw, peer.rawPub);
                        raw = bitLen ? full.subarray(0, bitLen / 8) : full;
                    } else {
                        throw new DOMException(`Unsupported deriveKey algorithm: ${alg.name}`, "NotSupportedError");
                    }
                    return await subtle.importKey("raw", raw, target, extractable, keyUsages);
                } catch (e) { throw wrapErr(e); }
            },

            async wrapKey(format, key, wrappingKey, wrapAlgo) {
                const exported = await subtle.exportKey(format, key);
                const data = String(format).toLowerCase() === "jwk"
                    ? new TextEncoder().encode(JSON.stringify(exported))
                    : exported;
                return subtle.encrypt(wrapAlgo, wrappingKey, data);
            },

            async unwrapKey(format, wrappedKey, unwrappingKey, unwrapAlgo, unwrappedKeyAlgo, extractable, keyUsages) {
                const plain = await subtle.decrypt(unwrapAlgo, unwrappingKey, wrappedKey);
                const data = String(format).toLowerCase() === "jwk"
                    ? JSON.parse(new TextDecoder().decode(plain))
                    : plain;
                return subtle.importKey(format, data, unwrappedKeyAlgo, extractable, keyUsages);
            },
        };
        Object.defineProperty(globalThis.crypto, "subtle", { value: subtle, enumerable: true, configurable: true });
    }
