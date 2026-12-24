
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
            shelf.script(shelf, site, add, extend, later, pack, unpack, parents, dispatch, dispatchAlone, state);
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

    const refuse = () => { throw new TypeError("Illegal constructor"); };
    /** `media.js` sets this on pages to provide video frames to `canvas.js`. */
    let frameOf = () => null;
    let canvasApi = null;
    const loadCanvas = () => {
        if (!canvasApi) {
            if (!worker) {
                for (const name of ["getContext", "toDataURL", "toBlob"]) delete elementProto[name];
            }
            const bundle = tools.canvas();
            canvasApi = bundle.script(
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
                typeof sizeOf === "function" ? sizeOf : () => null,
                typeof elementProto !== "undefined" ? elementProto : null,
                () => frameOf,
            );
        }
        return canvasApi;
    };
    if (!worker) {
        const noticedBeforeCanvas = noticed;
        noticed = (element, key) => {
            noticedBeforeCanvas(element, key);
            canvasApi?.onNoticed?.(element, key);
        };
        extend(elementProto, {
            getContext(kind, options) { loadCanvas(); return this.getContext(kind, options); },
            toDataURL(kind, quality) { loadCanvas(); return this.toDataURL(kind, quality); },
            toBlob(done, kind, quality) { loadCanvas(); return this.toBlob(done, kind, quality); },
        });
    }
    const canvasGlobals = [
        ...(!worker ? ["CanvasRenderingContext2D"] : []),
        "OffscreenCanvas", "OffscreenCanvasRenderingContext2D", "ImageBitmap",
        "ImageBitmapRenderingContext", "createImageBitmap", "ImageData", "Path2D",
        "CanvasGradient", "CanvasPattern", "TextMetrics",
        "WebGLObject", "WebGLRenderingContext", "WebGL2RenderingContext",
        "WebGLBuffer", "WebGLTexture", "WebGLFramebuffer", "WebGLRenderbuffer",
        "WebGLProgram", "WebGLShader", "WebGLVertexArrayObject", "WebGLSampler",
        "WebGLQuery", "WebGLTransformFeedback", "WebGLUniformLocation",
        "WebGLActiveInfo", "WebGLShaderPrecisionFormat", "WebGLSync",
        "WebGLContextEvent",
    ];
    for (const name of canvasGlobals) {
        if (missing(name)) {
            Object.defineProperty(globalThis, name, {
                configurable: true,
                get() { loadCanvas(); return globalThis[name]; },
                set(value) { add(name, value); },
            });
        }
    }
