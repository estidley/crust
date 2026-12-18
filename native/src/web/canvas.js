
    // --- Canvases ------------------------------------------------------------
    // `draw.drawing` is the prototype of drawing contexts. Most of it is in Rust. This adds the rest.
    const draw = tools.canvas();
    /** The context of each canvas, and what kind it is. */
    const contexts = new WeakMap();
    const owners = new WeakMap();
    const isCanvas = (thing) => thing?.localName === "canvas" || thing instanceof OffscreenCanvas;
    const broken = (message) => new DOMException(message, "InvalidStateError");
    const whole = (value) => Math.trunc(Number(value)) || 0;
    const positive = (value) => Math.max(0, Math.min(whole(value), 2 ** 31 - 1));
    const refuse = () => { throw new TypeError("Illegal constructor"); };

    /** Reads a size from an attribute the way HTML wants it. */
    const sizeIn = (element, name, normal) => {
        const digits = /^[ \t\n\f\r]*\+?(\d+)/.exec(element.getAttribute(name) ?? "");
        return digits ? positive(digits[1]) : normal;
    };
    const sizeOfCanvas = (canvas) => (canvas.localName === "canvas"
        ? [sizeIn(canvas, "width", 300), sizeIn(canvas, "height", 150)] : [canvas.width, canvas.height]);

    // WebGL is in a script of its own, and only starts on pages that use it.
    let drawsInDepth = null;
    const webgl = () => {
        if (!drawsInDepth) {
            const calls = draw.webgl();
            drawsInDepth = calls.script(calls, { drawable, owners, refuse, later });
            for (const [name, value] of Object.entries(drawsInDepth.interfaces)) add(name, value);
        }
        return drawsInDepth;
    };
    for (const name of [
        "WebGLObject", "WebGLRenderingContext", "WebGL2RenderingContext", "WebGLBuffer", "WebGLTexture", "WebGLFramebuffer",
        "WebGLRenderbuffer", "WebGLProgram", "WebGLShader", "WebGLVertexArrayObject", "WebGLSampler", "WebGLQuery",
        "WebGLTransformFeedback", "WebGLUniformLocation", "WebGLActiveInfo", "WebGLShaderPrecisionFormat", "WebGLSync",
        "WebGLContextEvent",
    ]) Object.defineProperty(globalThis, name, {
        configurable: true, get: () => webgl().interfaces[name], set: (value) => add(name, value),
    });
    const contextInDepth = (canvas, kind, options) => {
        const [width, height] = sizeOfCanvas(canvas);
        const sheet = draw.make(width, height, false, canvas.localName ? canvas : undefined);
        const made = webgl().open(canvas, sheet, kind === "webgl2", width, height, options);
        if (!made) {
            const statusMessage = "The graphics driver can't do this";
            canvas.dispatchEvent(new (webgl().interfaces.WebGLContextEvent)("webglcontextcreationerror", { statusMessage, cancelable: true }));
            return null;
        }
        contexts.set(canvas, { kind, context: made.context, sheet, size: [width, height], resize: made.resize });
        return made.context;
    };
    const resizeSheet = (known, width, height) => {
        draw.resize(known.sheet, width, height);
        known.resize?.(width, height);
    };

    const contextOf = (canvas, kind, options) => {
        if (kind === "experimental-webgl") kind = "webgl";
        const known = contexts.get(canvas);
        if (known) return known.kind === kind ? known.context : null;
        if (kind === "webgl" || kind === "webgl2") return contextInDepth(canvas, kind, options ?? {});
        if (kind !== "2d" && kind !== "bitmaprenderer") return null;
        const [width, height] = sizeOfCanvas(canvas);
        const sheet = draw.make(width, height, options?.alpha === false, canvas.localName ? canvas : undefined);
        const settings = {
            alpha: options?.alpha !== false, colorSpace: "srgb", colorType: "unorm8", desynchronized: false,
            willReadFrequently: Boolean(options?.willReadFrequently),
        };
        const context = kind === "2d" ? sheet : Object.create(ImageBitmapRenderingContext.prototype);
        // Contexts of canvases that aren't on a page have a name of their own.
        if (kind === "2d" && !canvas.localName && !worker) Object.setPrototypeOf(sheet, OffscreenCanvasRenderingContext2D.prototype);
        contexts.set(canvas, { kind, context, sheet, size: [width, height] });
        owners.set(context, { canvas, settings, sheet });
        return context;
    };

    /** What can be drawn: its pixels, and their size. Nothing, if it isn't there yet. */
    const pictures = new WeakMap();
    /** `media.js` knows what a video shows. */
    let frameOf = () => null;
    const drawable = (thing) => {
        if (isCanvas(thing)) {
            const known = contexts.get(thing);
            const [width, height] = known?.size ?? sizeOfCanvas(thing);
            if (!width || !height) throw broken("The canvas is empty");
            return { pixels: known ? known.sheet : draw.make(width, height, false), width, height };
        }
        if (thing instanceof ImageBitmap) {
            if (!bitmaps.get(thing)) throw broken("The picture is closed");
            return { pixels: bitmaps.get(thing), width: thing.width, height: thing.height, keeps: plainBitmaps.has(thing) ? 2 : 1 };
        }
        if (thing?.localName === "video") return frameOf(thing);
        if (thing?.localName !== "img") throw new TypeError("This can't be drawn");
        let known = pictures.get(thing);
        if (!known) {
            if (!thing.getAttribute("src")) return null;
            const news = sizeOf(thing);
            if (!news) return null;
            if (!news.ok) throw broken("The picture is broken");
            const pixels = draw.picture(album, thing, news.arrived, thing.hasAttribute("crossorigin"));
            if (!pixels) return null;
            const [width, height] = draw.size(pixels);
            pictures.set(thing, known = { pixels, width, height });
        }
        return known;
    };
    if (!worker) {
        const noticedBefore = noticed;
        noticed = (element, key) => {
            noticedBefore(element, key);
            if (key === "src" || key === "crossorigin") pictures.delete(element);
            else if ((key === "width" || key === "height") && contexts.has(element)) {
                const known = contexts.get(element);
                known.size = sizeOfCanvas(element);
                resizeSheet(known, ...known.size);
            }
        };

        // --- Sizes of elements ---
        for (const [name, normal] of [["width", 300], ["height", 150]]) {
            const shown = name === "width" ? "offsetWidth" : "offsetHeight";
            const natural = name === "width" ? "naturalWidth" : "naturalHeight";
            Object.defineProperty(elementProto, name, {
                configurable: true,
                get() {
                    switch (this.localName) {
                        case "canvas": return sizeIn(this, name, normal);
                        case "img": return (this.isConnected && this[shown]) || sizeIn(this, name, this[natural]);
                        case "video": case "source": return sizeIn(this, name, 0);
                        case "iframe": case "embed": case "object": case "table": case "td": case "th": case "col": case "hr": case "pre":
                            return this.getAttribute(name) ?? "";
                        default: return undefined;
                    }
                },
                set(value) {
                    if (/^(canvas|img|video|source)$/.test(this.localName)) {
                        // Numbers wrap around here, and the ones that are too large count as missing.
                        const size = Number(value) >>> 0;
                        this.setAttribute(name, String(size < 2 ** 31 ? size : this.localName === "canvas" ? normal : 0));
                    }
                    else if (/^(iframe|embed|object|table|td|th|col|hr|pre)$/.test(this.localName)) this.setAttribute(name, String(value));
                    else Object.defineProperty(this, name, { value, writable: true, configurable: true, enumerable: true });
                },
            });
        }
    }

    // --- Fonts ---
    const fontParts = new RegExp([
        "^((?:(?:normal|italic|oblique(?: -?[\\d.]+deg)?|small-caps|bold|bolder|lighter|[1-9]\\d{0,2}|1000",
        "|(?:(?:ultra|extra|semi)-)?(?:condensed|expanded)) )*)",
        "(?:([\\d.]+(?:e[+-]?\\d+)?)(px|pt|pc|in|cm|mm|q|rem|em|ex|ch|vw|vh|vmin|vmax|%)|((?:xx?-)?small|medium|(?:xx?x?-)?large|smaller|larger))",
        "(?: ?/ ?(?:normal|[\\d.]+[a-z%]*))? (.+)$",
    ].join(""), "i");
    const namedSizes = { "xx-small": 9, "x-small": 10, small: 13, medium: 16, large: 18, "x-large": 24, "xx-large": 32, "xxx-large": 48 };
    const namedWidths = {
        "ultra-condensed": 50, "extra-condensed": 62.5, condensed: 75, "semi-condensed": 87.5,
        "semi-expanded": 112.5, expanded: 125, "extra-expanded": 150, "ultra-expanded": 200,
    };
    const pixelsPer = { px: 1, pt: 4 / 3, pc: 16, in: 96, cm: 96 / 2.54, mm: 96 / 25.4, q: 96 / 101.6 };
    const genericFonts = /^(serif|sans-serif|monospace|cursive|fantasy|system-ui|math|emoji|ui-(serif|sans-serif|monospace|rounded))$/i;
    const fonts = new Map();
    const readLength = (number, unit, around, root) => {
        unit = unit.toLowerCase();
        if (pixelsPer[unit]) return number * pixelsPer[unit];
        switch (unit) {
            case "em": return number * around;
            case "%": return (number * around) / 100;
            case "ex": case "ch": return (number * around) / 2;
            case "rem": return number * root;
            case "vw": return (number * innerWidth) / 100;
            case "vh": return (number * innerHeight) / 100;
            default: return (number * Math[unit === "vmin" ? "min" : "max"](innerWidth, innerHeight)) / 100;
        }
    };
    const readFont = (text, canvas) => {
        const parts = fontParts.exec(text.trim().replace(/\s+/g, " "));
        if (!parts) return null;
        const [, before, number, unit, word, list] = parts;
        const size = (element) => (!worker && element?.isConnected && parseFloat(getComputedStyle(element).fontSize)) || 0;
        const around = /^(em|ex|ch|%)$/i.test(unit ?? "") || /er$/.test(word ?? "") ? size(canvas) || 10 : 10;
        const pixels = word
            ? namedSizes[word.toLowerCase()] ?? (word.toLowerCase() === "larger" ? around * 1.2 : around / 1.2)
            : readLength(Number(number), unit, around, size(document?.documentElement) || 16);
        if (!Number.isFinite(pixels)) return null;
        const families = (list.match(/"[^"]*"|'[^']*'|[^,"']+/g) ?? []).map((name) => name.trim()).filter(Boolean);
        if (!families.length || /(^|,)\s*(,|$)/.test(list) || families.some((name) => !/^(["'].*["']|-?[a-z_\u0080-￿][-\w\u0080-￿]*( -?[a-z_\u0080-￿][-\w\u0080-￿]*)*)$/i.test(name))) return null;
        let [style, caps, weight, width] = ["normal", "", 400, 100];
        for (const one of before.toLowerCase().match(/oblique -?[\d.]+deg|\S+/g) ?? []) {
            if (/^(italic|oblique)/.test(one)) style = one === "oblique" ? "italic" : one;
            else if (one === "small-caps") caps = one;
            else if (namedWidths[one]) width = namedWidths[one];
            else if (one !== "normal") weight = { bold: 700, bolder: 700, lighter: 100 }[one] ?? Number(one);
        }
        const names = families.map((name) => {
            const plain = name.replace(/^["']|["']$/g, "");
            return genericFonts.test(name) ? name.toLowerCase() : /^-?[a-z_][-\w]*$/i.test(plain) ? plain : `"${plain}"`;
        }).join(", ");
        const thick = weight === 400 ? "" : weight === 700 ? "bold" : weight;
        const shown = [style === "normal" ? "" : style, thick, caps, `${parseFloat(pixels.toFixed(4))}px`, names];
        return [shown.filter((part) => part !== "").join(" "), names, pixels, style, weight, width];
    };
    const spacings = new WeakMap();
    const setSpacing = (context, which, value) => {
        const parts = /^\s*(-?[\d.]+(?:e[+-]?\d+)?)([a-z]+)\s*$/i.exec(value);
        if (!parts || !/^(px|pt|pc|in|cm|mm|q|em|rem)$/i.test(parts[2])) return;
        const size = parseFloat(/([\d.]+)px/.exec(draw.font(context))?.[1]) || 10;
        const now = spacings.get(context) ?? { letter: [0, "0px"], word: [0, "0px"] };
        now[which] = [readLength(Number(parts[1]), parts[2], size, 16), `${Number(parts[1])}${parts[2].toLowerCase()}`];
        spacings.set(context, now);
        draw.spacing(context, now.letter[0], now.word[0]);
    };

    // --- What contexts can do besides drawing shapes ---
    class TextMetrics {
        constructor() { refuse(); }
    }
    const measures = new WeakMap();
    for (const [at, name] of [
        "width", "actualBoundingBoxLeft", "actualBoundingBoxRight", "fontBoundingBoxAscent", "fontBoundingBoxDescent",
        "actualBoundingBoxAscent", "actualBoundingBoxDescent", "emHeightAscent", "emHeightDescent",
        "hangingBaseline", "alphabeticBaseline", "ideographicBaseline",
    ].entries()) {
        Object.defineProperty(TextMetrics.prototype, name, { configurable: true, enumerable: true, get() { return measures.get(this)[at]; } });
    }

    class ImageData {
        constructor(first, second, third, fourth) {
            let [data, width, height, settings] = [first, second, third, fourth];
            if (ArrayBuffer.isView(first)) {
                if (!(first instanceof Uint8ClampedArray)) throw new TypeError("The data has to be a Uint8ClampedArray");
                width = positive(second);
                if (!first.length || first.length % 4) throw broken("The data isn't a list of pixels");
                if (!width || (first.length / 4) % width) throw new DOMException("The width doesn't fit the data", "IndexSizeError");
                if (third !== undefined && positive(third) !== first.length / 4 / width) throw new DOMException("The height doesn't fit the data", "IndexSizeError");
                height = first.length / 4 / width;
            } else {
                [width, height, settings] = [positive(first), positive(second), third];
                if (!width || !height) throw new DOMException("The size is 0", "IndexSizeError");
                data = new Uint8ClampedArray(width * height * 4);
            }
            const fixed = { data, width, height, colorSpace: settings?.colorSpace ?? "srgb" };
            for (const [name, value] of Object.entries(fixed)) Object.defineProperty(this, name, { value, enumerable: true });
        }
    }

    const matrixOf = (numbers) => new DOMMatrix(numbers);
    const drawingProto = draw.drawing;
    extend(drawingProto, {
        get canvas() { return owners.get(this)?.canvas; },
        getContextAttributes() { return { ...owners.get(this).settings }; },
        get font() { return draw.font(this); },
        set font(text) {
            text = String(text);
            const relative = /[\d.](em|ex|ch|rem|v[wh]|vmin|vmax|%)|smaller|larger/i.test(text);
            let font = relative ? undefined : fonts.get(text);
            if (font === undefined) {
                font = readFont(text, owners.get(this)?.canvas);
                if (fonts.size > 500) fonts.clear();
                if (!relative) fonts.set(text, font);
            }
            if (font) draw.font(this, ...font);
        },
        get letterSpacing() { return spacings.get(this)?.letter[1] ?? "0px"; },
        set letterSpacing(value) { setSpacing(this, "letter", value); },
        get wordSpacing() { return spacings.get(this)?.word[1] ?? "0px"; },
        set wordSpacing(value) { setSpacing(this, "word", value); },
        get direction() { return draw.direction(this); },
        set direction(value) { draw.direction(this, value); },
        getTransform() { return matrixOf(draw.matrix(this)); },
        measureText(text) {
            const metrics = Object.create(TextMetrics.prototype);
            measures.set(metrics, draw.measure(this, text));
            return metrics;
        },
        drawImage(source, a, b, c, d, e, f, g, h) {
            const count = arguments.length;
            if (count !== 3 && count !== 5 && count !== 9) throw new TypeError(`drawImage takes 3, 5 or 9 arguments, not ${count}`);
            const found = drawable(source);
            if (!found) return;
            const { pixels, width, height } = found;
            if (count === 3) draw.stamp(this, pixels, 0, 0, width, height, a, b, width, height);
            else if (count === 5) draw.stamp(this, pixels, 0, 0, width, height, a, b, c, d);
            else draw.stamp(this, pixels, a, b, c, d, e, f, g, h);
        },
        createPattern(source, repetition) {
            repetition = repetition === null || repetition === "" ? "repeat" : String(repetition);
            if (!/^(repeat(-[xy])?|no-repeat)$/.test(repetition)) throw new DOMException(`${repetition} is not a way to repeat`, "SyntaxError");
            const found = drawable(source);
            return found ? draw.pattern(found.pixels, /^repeat(-x)?$/.test(repetition), /^repeat(-y)?$/.test(repetition)) : null;
        },
        createImageData(width, height) {
            if (width instanceof ImageData) return new ImageData(width.width, width.height);
            return new ImageData(Math.abs(whole(width)), Math.abs(whole(height)));
        },
        getImageData(x, y, width, height) {
            if (arguments.length < 4) throw new TypeError("getImageData takes 4 arguments");
            [x, y, width, height] = [whole(x), whole(y), whole(width), whole(height)];
            if (!width || !height) throw new DOMException("The size is 0", "IndexSizeError");
            if (width < 0) [x, width] = [x + width, -width];
            if (height < 0) [y, height] = [y + height, -height];
            if (width * height > 2 ** 28) throw new RangeError("That's too much at once");
            const bytes = draw.read(this, x, y, width, height);
            if (!bytes) throw new DOMException("The canvas has pictures of another site", "SecurityError");
            const pixels = new Uint8ClampedArray(bytes);
            // Shields: tiny per-site, per-session noise so canvas readback can't fingerprint.
            if (fpBlock && pixels.length >= 4) {
                let h = (fpSeed ^ width ^ (height << 16)) >>> 0;
                const step = Math.max(4, Math.floor(pixels.length / 64) & ~3);
                for (let i = 0; i + 3 < pixels.length; i += step) {
                    if (pixels[i + 3] === 0) continue;
                    h = (Math.imul(h, 1664525) + 1013904223) >>> 0;
                    const ch = i + (h % 3);
                    pixels[ch] = Math.max(0, Math.min(255, pixels[ch] + ((h & 8) ? 1 : -1)));
                }
            }
            return new ImageData(pixels, width);
        },
        putImageData(image, x, y, left = 0, top = 0, width = image.width, height = image.height) {
            if (!(image instanceof ImageData)) throw new TypeError("This is no ImageData");
            [left, top, width, height] = [left, top, width, height].map(whole);
            if (width < 0) [left, width] = [left + width, -width];
            if (height < 0) [top, height] = [top + height, -height];
            const { data } = image;
            draw.write(this, data.buffer, data.byteOffset, image.width, image.height, whole(x), whole(y), left, top, left + width, top + height);
        },
    });
    // The same corners for contexts and for paths.
    const roundRect = function (x, y, width, height, radii = 0) {
        [x, y, width, height] = [x, y, width, height].map(Number);
        const list = (typeof radii === "object" && radii !== null && Symbol.iterator in radii ? [...radii] : [radii]).map((radius) => {
            const [across, down] = typeof radius === "object" && radius ? [Number(radius.x ?? 0), Number(radius.y ?? 0)] : [Number(radius), Number(radius)];
            if (across < 0 || down < 0) throw new RangeError("A radius is negative");
            return [across, down];
        });
        if (!list.length || list.length > 4) throw new RangeError("There have to be 1 to 4 radii");
        if (![x, y, width, height, ...list.flat()].every(Number.isFinite)) return;
        let [one, two, three, four] = [list[0], list[1] ?? list[0], list[2] ?? list[0], list[3] ?? list[1] ?? list[0]].map((radius) => [...radius]);
        // Going left or up mirrors the corners.
        if (width < 0) [x, width, one, two, three, four] = [x + width, -width, two, one, four, three];
        if (height < 0) [y, height, one, two, three, four] = [y + height, -height, four, three, two, one];
        const fit = Math.min(1, ...[
            [width, one[0] + two[0]], [width, four[0] + three[0]], [height, one[1] + four[1]], [height, two[1] + three[1]],
        ].map(([room, need]) => (need ? room / need : 1)));
        for (const radius of [one, two, three, four]) radius.forEach((value, at) => { radius[at] = value * fit; });
        const quarter = Math.PI / 2;
        const corner = ([across, down], cx, cy, from) => {
            if (across && down) this.ellipse(cx, cy, across, down, 0, from, from + quarter);
            else this.lineTo(cx + (from === 0 || from === -quarter ? across : -across), cy + (from === 0 || from === quarter ? down : -down));
        };
        this.moveTo(x + one[0], y);
        corner(two, x + width - two[0], y + two[1], -quarter);
        corner(three, x + width - three[0], y + height - three[1], 0);
        corner(four, x + four[0], y + height - four[1], quarter);
        corner(one, x + one[0], y + one[1], 2 * quarter);
        this.closePath();
        this.moveTo(x, y);
    };
    extend(drawingProto, { roundRect });
    extend(draw.way, {
        roundRect,
        addPath(path, matrix) {
            const { a = 1, b = 0, c = 0, d = 1, e = 0, f = 0 } = matrix ?? {};
            draw.addPath(this, path, a, b, c, d, e, f);
        },
    });
    const named = (name, proto, make = refuse) => {
        const made = make;
        Object.defineProperty(made, "name", { value: name, configurable: true });
        made.prototype = proto;
        Object.defineProperty(proto, "constructor", { value: made, writable: true, configurable: true });
        Object.defineProperty(proto, Symbol.toStringTag, { value: name, configurable: true });
        add(name, made);
    };
    if (!worker) named("CanvasRenderingContext2D", drawingProto, function () { refuse(); });
    named("OffscreenCanvasRenderingContext2D", worker ? drawingProto : Object.create(drawingProto), function () { refuse(); });
    if (!worker) drawingProto.constructor = CanvasRenderingContext2D;
    named("Path2D", draw.way, function (from) {
        if (!new.target) throw new TypeError("Path2D needs new");
        return draw.path(from);
    });
    named("CanvasGradient", draw.gradient, function () { refuse(); });
    named("CanvasPattern", draw.tiles, function () { refuse(); });
    add("TextMetrics", TextMetrics);
    add("ImageData", ImageData);

    // --- Canvases as files, and off the page ---
    const unreadable = () => new DOMException("The canvas has pictures of another site", "SecurityError");
    const fileOf = (canvas, kind, quality) => {
        const [width, height] = sizeOfCanvas(canvas);
        if (!width || !height) return undefined;
        const sheet = contexts.get(canvas)?.sheet ?? draw.make(width, height, false);
        const file = draw.encode(sheet, String(kind).toLowerCase(), quality);
        if (file === null) throw unreadable();
        return file && { type: file[0], letters: toLetters(new Uint8Array(file[1])) };
    };
    /** With Shields fingerprinting protection, exports go through noised pixels too. */
    const noisyCopy = (canvas) => {
        const context = contexts.get(canvas);
        const [width, height] = sizeOfCanvas(canvas);
        if (!context || typeof context.getImageData !== "function" || !width || !height) return canvas;
        try {
            const image = context.getImageData(0, 0, width, height);
            const copy = document.createElement("canvas");
            copy.width = width;
            copy.height = height;
            copy.getContext("2d").putImageData(image, 0, 0);
            return copy;
        } catch {
            return canvas;
        }
    };
    const asBlob = ({ type, letters }) => {
        const blob = new Blob([], { type });
        contents.set(blob, letters);
        return blob;
    };
    if (!worker) extend(elementProto, {
        getContext(kind, options) { return this.localName === "canvas" ? contextOf(this, String(kind), options) : null; },
        toDataURL(kind = "image/png", quality) {
            const file = fpBlock ? fileOf(noisyCopy(this), kind, quality) : fileOf(this, kind, quality);
            return file ? `data:${file.type};base64,${btoa(file.letters)}` : "data:,";
        },
        toBlob(done, kind = "image/png", quality) {
            const file = fpBlock ? fileOf(noisyCopy(this), kind, quality) : fileOf(this, kind, quality);
            later(() => done(file ? asBlob(file) : null));
        },
    });

    const bitmaps = new WeakMap();
    /** Those that a page wants without their colors multiplied by alpha, which only WebGL tells apart. */
    const plainBitmaps = new WeakSet();
    class ImageBitmap {
        constructor(secret, pixels) {
            if (secret !== bitmaps) refuse();
            bitmaps.set(this, pixels);
        }
        get width() { return bitmaps.get(this) ? draw.size(bitmaps.get(this))[0] : 0; }
        get height() { return bitmaps.get(this) ? draw.size(bitmaps.get(this))[1] : 0; }
        close() { bitmaps.set(this, null); }
    }
    add("ImageBitmap", ImageBitmap);
    class ImageBitmapRenderingContext {
        constructor() { refuse(); }
        get canvas() { return owners.get(this).canvas; }
        transferFromImageBitmap(bitmap) {
            const { canvas, sheet } = owners.get(this);
            if (!bitmap) return draw.resize(sheet, ...sizeOfCanvas(canvas));
            const { width, height } = bitmap;
            draw.resize(sheet, width, height);
            draw.stamp(sheet, bitmaps.get(bitmap), 0, 0, width, height, 0, 0, width, height);
            bitmap.close();
        }
    }
    add("ImageBitmapRenderingContext", ImageBitmapRenderingContext);

    class OffscreenCanvas extends EventTarget {
        #size;
        constructor(width, height) {
            super();
            this.#size = [positive(width), positive(height)];
        }
        get width() { return this.#size[0]; }
        set width(value) { this.#resize(0, value); }
        get height() { return this.#size[1]; }
        set height(value) { this.#resize(1, value); }
        #resize(which, value) {
            this.#size[which] = positive(value);
            const known = contexts.get(this);
            if (!known) return;
            known.size = [...this.#size];
            resizeSheet(known, ...this.#size);
        }
        getContext(kind, options) { return contextOf(this, String(kind), options); }
        async convertToBlob({ type = "image/png", quality } = {}) {
            const file = fileOf(this, type, quality);
            if (!file) throw broken("The canvas is empty");
            return asBlob(file);
        }
        transferToImageBitmap() {
            const known = contexts.get(this);
            if (!known) throw broken("The canvas has no context");
            const [width, height] = this.#size;
            const bitmap = new ImageBitmap(bitmaps, draw.copy(known.sheet, 0, 0, width, height, width, height, false, false));
            resizeSheet(known, width, height);
            return bitmap;
        }
    }
    add("OffscreenCanvas", OffscreenCanvas);

    add("createImageBitmap", async (source, ...rest) => {
        const options = (rest.length === 1 || rest.length === 5 ? rest.at(-1) : undefined) ?? {};
        let found;
        if (source instanceof Blob) {
            const pixels = draw.decode(toBytes(contents.get(source)).buffer);
            if (!pixels) throw broken("The picture can't be read");
            const [width, height] = draw.size(pixels);
            found = { pixels, width, height };
        } else if (source instanceof ImageData) {
            const { data, width, height } = source;
            found = { pixels: draw.raw(data.buffer, data.byteOffset, width, height), width, height };
        } else {
            found = drawable(source);
            if (!found) throw broken("The picture isn't loaded");
        }
        let [x, y, width, height] = rest.length >= 4 ? rest.slice(0, 4).map(whole) : [0, 0, found.width, found.height];
        if (!width || !height) throw new RangeError("The size is 0");
        if (width < 0) [x, width] = [x + width, -width];
        if (height < 0) [y, height] = [y + height, -height];
        const { resizeWidth, resizeHeight } = options;
        const across = positive(resizeWidth ?? (resizeHeight ? Math.ceil((width * resizeHeight) / height) : width));
        const down = positive(resizeHeight ?? (resizeWidth ? Math.ceil((height * resizeWidth) / width) : height));
        if (!across || !down) throw broken("The new size is 0");
        const made = new ImageBitmap(bitmaps, draw.copy(found.pixels, x, y, width, height, across, down, options.resizeQuality !== "pixelated", options.imageOrientation === "flipY"));
        if (options.premultiplyAlpha === "none") plainBitmaps.add(made);
        return made;
    });
