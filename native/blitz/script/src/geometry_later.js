// The geometry interfaces are made the first time a script uses one, so that
// pages and workers that never do don't keep them.
(function () {
    const load = globalThis.__blitz_load_geometry;
    delete globalThis.__blitz_load_geometry;
    // What the geometry script hands back once it has run.
    const later = { startupClone: globalThis.structuredClone, made: null };
    const all = [
        "DOMPointReadOnly", "DOMPoint", "DOMRectReadOnly", "DOMRect", "DOMRectList", "DOMQuad",
        "DOMMatrixReadOnly", "DOMMatrix", "SVGPoint", "SVGRect", "SVGMatrix", "WebKitCSSMatrix",
        "MessagePort", "MessageChannel",
    ];
    // Something the engine has already is left as it is.
    const names = all.filter((name) => !(name in globalThis));
    let started = false;
    const ready = () => {
        if (!started) {
            started = true;
            for (const name of names) delete globalThis[name];
            globalThis.__blitz_geometry_later = later;
            try {
                load();
            } finally {
                delete globalThis.__blitz_geometry_later;
            }
        }
        return later.made;
    };
    for (const name of names) {
        Object.defineProperty(globalThis, name, {
            configurable: true,
            enumerable: false,
            get() {
                ready();
                return globalThis[name];
            },
            set(value) {
                ready();
                globalThis[name] = value;
            },
        });
    }
    // Element rectangles are `DOMRect`s from the start, as if the interfaces had
    // been made before the page ran.
    const root = typeof document !== "undefined" ? document.documentElement : null;
    if (root) {
        const elementProto = Object.getPrototypeOf(root);
        const nativeBoundingRect = elementProto.getBoundingClientRect;
        const nativeClientRects = elementProto.getClientRects;
        Object.defineProperties(elementProto, {
            getBoundingClientRect: {
                value: function getBoundingClientRect() {
                    return ready().toDomRect(nativeBoundingRect.call(this));
                },
                writable: true,
                configurable: true,
            },
            getClientRects: {
                value: function getClientRects() {
                    return ready().toDomRects(nativeClientRects.call(this));
                },
                writable: true,
                configurable: true,
            },
        });
    }
})();
