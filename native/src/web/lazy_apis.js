
    // --- Lazy Web APIs (loaded on first access to save memory per page & worker) ---
    let wasmLoaded = false;
    const loadWasm = () => {
        if (wasmLoaded) return;
        wasmLoaded = true;
        const w = tools.wasm();
        w.script(w, add);
    };
    if (missing("WebAssembly")) {
        Object.defineProperty(globalThis, "WebAssembly", {
            configurable: true,
            get() { loadWasm(); return globalThis.WebAssembly; },
            set(value) { wasmLoaded = true; add("WebAssembly", value); },
        });
    }

    let cryptoLoaded = false;
    const loadCrypto = () => {
        if (cryptoLoaded) return;
        cryptoLoaded = true;
        const c = tools.crypto();
        c.script(c, add);
    };
    if (globalThis.crypto && !("subtle" in globalThis.crypto)) {
        Object.defineProperty(globalThis.crypto, "subtle", {
            enumerable: true,
            configurable: true,
            get() { loadCrypto(); return globalThis.crypto.subtle; },
            set(value) {
                cryptoLoaded = true;
                Object.defineProperty(globalThis.crypto, "subtle", { value, writable: true, enumerable: true, configurable: true });
            },
        });
    }
    if (missing("CryptoKey")) {
        Object.defineProperty(globalThis, "CryptoKey", {
            configurable: true,
            get() { loadCrypto(); return globalThis.CryptoKey; },
            set(value) { cryptoLoaded = true; add("CryptoKey", value); },
        });
    }

    if (site && missing("indexedDB")) {
        let dbLoaded = false;
        const loadDatabase = () => {
            if (dbLoaded) return;
            dbLoaded = true;
            const shelf = tools.database();
            shelf.script(shelf, site, add, extend, later, pack, unpack, parents, dispatch, state);
        };
        for (const name of [
            "indexedDB", "IDBFactory", "IDBDatabase", "IDBObjectStore", "IDBIndex",
            "IDBCursor", "IDBCursorWithValue", "IDBKeyRange", "IDBRequest",
            "IDBOpenDBRequest", "IDBTransaction", "IDBVersionChangeEvent",
        ]) {
            if (missing(name)) {
                Object.defineProperty(globalThis, name, {
                    enumerable: name === "indexedDB",
                    configurable: true,
                    get() { loadDatabase(); return globalThis[name]; },
                    set(value) { add(name, value); },
                });
            }
        }
    }

    if (worker) {
        let canvasLoaded = false;
        const loadWorkerCanvas = () => {
            if (canvasLoaded) return;
            canvasLoaded = true;
            const bundle = tools.canvasWorker();
            bundle.script(
                { canvas: () => bundle.draw },
                add,
                extend,
                later,
                worker,
                document,
                album,
                fpBlock,
                fpSeed,
                toBytes,
                toLetters,
                contents,
                () => null,
                () => {},
                null,
            );
        };
        for (const name of [
            "OffscreenCanvas", "OffscreenCanvasRenderingContext2D", "ImageBitmap",
            "ImageBitmapRenderingContext", "createImageBitmap", "ImageData", "Path2D",
            "CanvasGradient", "CanvasPattern", "TextMetrics",
            "WebGLObject", "WebGLRenderingContext", "WebGL2RenderingContext",
            "WebGLBuffer", "WebGLTexture", "WebGLFramebuffer", "WebGLRenderbuffer",
            "WebGLProgram", "WebGLShader", "WebGLVertexArrayObject", "WebGLSampler",
            "WebGLQuery", "WebGLTransformFeedback", "WebGLUniformLocation",
            "WebGLActiveInfo", "WebGLShaderPrecisionFormat", "WebGLSync",
            "WebGLContextEvent",
        ]) {
            if (missing(name)) {
                Object.defineProperty(globalThis, name, {
                    configurable: true,
                    get() { loadWorkerCanvas(); return globalThis[name]; },
                    set(value) { add(name, value); },
                });
            }
        }
    }
