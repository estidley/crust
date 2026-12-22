    // --- Animations that scripts start ------------------------------------------
    // The engine runs them like CSS animations. This keeps their clocks, and tells scripts when
    // they are over. An element's CSS animations stop while a script animates the element.
    if (missing("Animation")) {
    const now = () => performance.now();
    const TIMING = { delay: 0, direction: "normal", duration: "auto", easing: "linear", endDelay: 0, fill: "auto", iterationStart: 0, iterations: 1 };
    const DIRECTIONS = ["normal", "reverse", "alternate", "alternate-reverse"];
    const FILLS = ["none", "forwards", "backwards", "both", "auto"];
    const CURVES = { ease: [0.25, 0.1, 0.25, 1], "ease-in": [0.42, 0, 1, 1], "ease-out": [0, 0, 0.58, 1], "ease-in-out": [0.42, 0, 0.58, 1] };

    const timingOf = (options, from = TIMING) => {
        const timing = { ...from };
        if (typeof options === "number") options = { duration: options };
        for (const name in TIMING) if (options?.[name] !== undefined) timing[name] = options[name];
        for (const name of ["delay", "endDelay", "iterationStart", "iterations"]) timing[name] = Number(timing[name]);
        if (timing.duration !== "auto") timing.duration = Number(timing.duration);
        const isWrong = (value) => Number.isNaN(value) || value < 0;
        if (isWrong(timing.duration) || isWrong(timing.iterations) || isWrong(timing.iterationStart)) throw new TypeError("An animation needs times that aren't negative");
        if (!DIRECTIONS.includes(timing.direction)) throw new TypeError(`${timing.direction} isn't a direction`);
        if (!FILLS.includes(timing.fill)) throw new TypeError(`${timing.fill} isn't a way to fill`);
        return timing;
    };
    const cssName = (name) => name === "cssOffset" ? "offset" : name === "cssFloat" ? "float" : name.startsWith("--") ? name : name.replace(/[A-Z]/g, (letter) => "-" + letter.toLowerCase());
    const NOT_STYLES = new Set(["offset", "easing", "composite", "computedOffset"]);
    /** Turns both ways to write keyframes into a list with a place for each. */
    const framesOf = (keyframes) => {
        if (keyframes == null) return [];
        let frames;
        if (typeof keyframes[Symbol.iterator] === "function") {
            frames = [...keyframes].map((frame) => ({ ...frame, offset: frame.offset ?? null, easing: frame.easing ?? "linear", composite: frame.composite ?? "auto" }));
        } else {
            // One list for each property, each spread over the whole time.
            const places = new Map();
            const listOf = (value) => Array.isArray(value) ? value : [value];
            for (const name of Object.keys(keyframes)) {
                if (NOT_STYLES.has(name)) continue;
                const values = listOf(keyframes[name]);
                values.forEach((value, at) => {
                    const place = values.length === 1 ? 1 : at / (values.length - 1);
                    if (!places.has(place)) places.set(place, { offset: null, easing: "linear", composite: "auto", computedOffset: place });
                    places.get(place)[name] = value;
                });
            }
            frames = [...places.values()].sort((a, b) => a.computedOffset - b.computedOffset);
            const offsets = keyframes.offset === undefined ? [] : listOf(keyframes.offset);
            const easings = keyframes.easing === undefined ? [] : listOf(keyframes.easing);
            frames.forEach((frame, at) => {
                if (offsets[at] != null) frame.offset = offsets[at];
                if (easings.length) frame.easing = easings[at % easings.length];
            });
        }
        let last = 0;
        for (const { offset } of frames) {
            if (offset === null) continue;
            if (!(offset >= last && offset <= 1)) throw new TypeError("Keyframes need offsets from 0 to 1, in order");
            last = offset;
        }
        // Frames without a place are spread evenly between those that have one.
        frames.forEach((frame) => { if (frame.offset !== null) frame.computedOffset = Number(frame.offset); });
        if (frames.length && frames.some((frame) => frame.computedOffset === undefined)) {
            frames.at(-1).computedOffset ??= 1;
            if (frames.length > 1) frames[0].computedOffset ??= 0;
            for (let at = 1; at < frames.length; at++) {
                if (frames[at].computedOffset !== undefined) continue;
                let next = at;
                while (frames[next].computedOffset === undefined) next++;
                const from = frames[at - 1].computedOffset;
                const step = (frames[next].computedOffset - from) / (next - at + 1);
                for (let place = 1; at < next; at++, place++) frames[at].computedOffset = from + step * place;
            }
        }
        return frames;
    };
    const mix = (from, to, part) => from + (to - from) * part;
    /** Cuts a timing curve where its value is `value`: the time there, and what comes before and after. */
    const cut = ([x1, y1, x2, y2], value) => {
        const at = (a, b, t) => 3 * a * t * (1 - t) ** 2 + 3 * b * t * t * (1 - t) + t ** 3;
        let [low, high] = [0, 1];
        for (let round = 0; round < 40; round++) {
            const middle = (low + high) / 2;
            if (at(y1, y2, middle) < value) low = middle; else high = middle;
        }
        const t = (low + high) / 2;
        const half = (p1, p2) => {
            const [a, b, c] = [mix(0, p1, t), mix(p1, p2, t), mix(p2, 1, t)];
            const [d, e] = [mix(a, b, t), mix(b, c, t)];
            const point = mix(d, e, t);
            return { point, before: [a / point, d / point], after: [(e - point) / (1 - point), (c - point) / (1 - point)] };
        };
        const [x, y] = [half(x1, x2), half(y1, y2)];
        const curve = (side) => [x[side][0], y[side][0], x[side][1], y[side][1]];
        return { time: x.point, before: curve("before"), after: curve("after") };
    };
    /** Writes keyframes as CSS. The curve of the whole effect is cut up among them. */
    const written = (frames, easing) => {
        let curve = CURVES[easing] ?? easing.match(/^cubic-bezier\(([^)]*)\)$/)?.[1].split(",").map(Number);
        const isPlain = frames.every((frame) => frame.easing === "linear");
        const places = frames.map((frame) => frame.computedOffset);
        const curves = frames.map((frame) => frame.easing);
        if (curve && isPlain && frames.length > 1) {
            let [start, from] = [0, 0];
            for (let at = 0; at < frames.length; at++) {
                const place = frames[at].computedOffset;
                if (place <= 0 || place >= 1) continue;
                const { time, before, after } = cut(curve, (place - from) / (1 - from));
                if (at) curves[at - 1] = `cubic-bezier(${before})`;
                start = places[at] = mix(start, 1, time);
                from = place;
                curve = after;
            }
            const last = places.findLastIndex((place) => place < 1);
            if (last >= 0) curves[last] = `cubic-bezier(${curve})`;
        } else if (easing !== "linear" && isPlain) curves.fill(easing);
        return frames.map((frame, at) => {
            const styles = Object.keys(frame).filter((name) => !NOT_STYLES.has(name)).map((name) => `${cssName(name)}:${String(frame[name]).replace(/[{};]/g, "")}`);
            return `${+(places[at] * 100).toFixed(5)}%{${styles.join(";")};animation-timing-function:${curves[at]}}`;
        }).join("");
    };

    class KeyframeEffect {
        #frames;
        #timing;
        composite = "replace";
        constructor(target, keyframes, options) {
            if (target instanceof KeyframeEffect) {
                this.target = target.target;
                this.pseudoElement = target.pseudoElement;
                this.#frames = target.getKeyframes();
                this.#timing = timingOf(target.getTiming());
                return;
            }
            if (target !== null && !(target instanceof Element)) throw new TypeError("Only elements can be animated");
            this.target = target;
            this.pseudoElement = options?.pseudoElement ?? null;
            this.composite = options?.composite ?? "replace";
            this.#frames = framesOf(keyframes);
            this.#timing = timingOf(options);
        }
        getKeyframes() { return this.#frames.map((frame) => ({ ...frame })); }
        setKeyframes(keyframes) { this.#frames = framesOf(keyframes); restarted.get(this)?.(); }
        getTiming() { return { ...this.#timing }; }
        updateTiming(timing) { this.#timing = timingOf(timing, this.#timing); restarted.get(this)?.(); }
        getComputedTiming() {
            const { delay, endDelay, iterations, fill, ...timing } = this.#timing;
            const duration = timing.duration === "auto" ? 0 : timing.duration;
            const activeDuration = duration && iterations ? duration * iterations : 0;
            const localTime = owners.get(this)?.currentTime ?? null;
            const place = localTime === null || !duration ? null : (localTime - delay) / duration;
            const isIn = place !== null && place >= 0 && place < iterations;
            const currentIteration = isIn ? Math.floor(place) : null;
            const isBack = isIn && (/^alternate/.test(timing.direction) ? currentIteration % 2 === (timing.direction === "alternate" ? 1 : 0) : timing.direction === "reverse");
            return { ...timing, delay, endDelay, iterations, duration, fill: fill === "auto" ? "none" : fill, activeDuration, endTime: Math.max(0, delay + activeDuration + endDelay), localTime, currentIteration, progress: isIn ? (isBack ? 1 - place % 1 : place % 1) : null };
        }
    }
    /** What an effect does when it changes, and the animation it belongs to. */
    const restarted = new WeakMap();
    const owners = new WeakMap();
    /** The animations that do something to each element, in the order in which they began. */
    const running = new Map();
    /** Gives an element the styles of all its animations. */
    const show = (element) => {
        const styles = [...running.get(element) ?? []].map((animation) => styleOf(animation)).filter(Boolean);
        if (styles.length) tools.animate(element, `animation:${styles.join(",")}`);
        else tools.animate(element);
    };
    let styleOf;

    class AnimationPlaybackEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            this.currentTime = init.currentTime ?? null;
            this.timelineTime = init.timelineTime ?? null;
        }
    }
    class AnimationTimeline { get currentTime() { return null; } }
    class DocumentTimeline extends AnimationTimeline {
        #origin;
        constructor({ originTime = 0 } = {}) { super(); this.#origin = originTime; }
        get currentTime() { return now() - this.#origin; }
    }

    class Animation extends EventTarget {
        #effect;
        #start = null;
        #hold = null;
        #rate = 1;
        #timer = 0;
        #turn = 0;
        #isOver = false;
        #finished;
        #ready;
        id = "";
        onfinish = null;
        oncancel = null;
        onremove = null;
        replaceState = "active";
        pending = false;
        static { styleOf = (animation) => animation.#style(); }
        constructor(effect = null, timeline = document.timeline) {
            super();
            this.timeline = timeline;
            this.#promise();
            this.#ready = Promise.resolve(this);
            this.effect = effect;
        }
        #promise() {
            this.#finished = Promise.withResolvers();
            // Nobody has to listen when an animation is canceled.
            this.#finished.promise.catch(() => {});
        }
        get effect() { return this.#effect ?? null; }
        set effect(effect) {
            if (this.#effect) {
                this.#hide();
                restarted.delete(this.#effect);
                owners.delete(this.#effect);
            }
            this.#effect = effect;
            if (!effect) return;
            owners.set(effect, this);
            restarted.set(effect, () => this.#update(true));
            this.#update(true);
        }
        get finished() { return this.#finished.promise; }
        get ready() { return this.#ready; }
        get #end() { return this.#effect?.getComputedTiming().endTime ?? 0; }
        get currentTime() {
            if (this.#hold !== null) return this.#hold;
            return this.#start === null ? null : (now() - this.#start) * this.#rate;
        }
        set currentTime(time) {
            if (time === null) {
                if (this.currentTime !== null) throw new TypeError("An animation that has a time can't lose it");
                return;
            }
            time = Number(time);
            if (this.#hold !== null || this.#start === null) this.#hold = time;
            else this.#start = now() - time / this.#rate;
            this.#isOver = false;
            this.#update(true);
        }
        get startTime() { return this.#start; }
        set startTime(time) {
            this.#start = time === null ? null : Number(time);
            this.#hold = null;
            this.#update(true);
        }
        get playbackRate() { return this.#rate; }
        set playbackRate(rate) {
            const time = this.currentTime;
            this.#rate = Number(rate);
            if (time !== null) this.currentTime = time;
        }
        updatePlaybackRate(rate) { this.playbackRate = rate; }
        get playState() {
            const time = this.currentTime;
            if (time === null) return "idle";
            if (this.#start === null) return this.#isOver ? "finished" : "paused";
            return (this.#rate > 0 && time >= this.#end) || (this.#rate < 0 && time <= 0) ? "finished" : "running";
        }
        play() {
            let time = this.currentTime;
            if (this.#rate >= 0 && (time === null || time < 0 || time >= this.#end)) time = 0;
            else if (this.#rate < 0 && (time === null || time <= 0 || time > this.#end)) {
                if (this.#end === Infinity) throw new DOMException("An endless animation can't start at its end", "InvalidStateError");
                time = this.#end;
            }
            if (this.#isOver) this.#promise();
            this.#isOver = false;
            const wasPaused = this.#hold !== null && time === this.#hold;
            this.#hold = null;
            this.#start = now() - time / (this.#rate || 1);
            this.#ready = Promise.resolve(this);
            this.#update(!wasPaused);
        }
        pause() {
            this.#hold = this.currentTime ?? 0;
            this.#start = null;
            this.#isOver = false;
            this.#ready = Promise.resolve(this);
            this.#update(false);
        }
        reverse() {
            this.#rate = -this.#rate;
            const time = this.currentTime;
            this.#hold = this.#start === null ? this.#hold : -time;
            this.play();
        }
        finish() {
            if (!this.#rate || (this.#rate > 0 && this.#end === Infinity)) throw new DOMException("This animation has no end", "InvalidStateError");
            this.#over(this.#rate > 0 ? this.#end : 0);
        }
        cancel() {
            clearTimeout(this.#timer);
            const wasOn = this.playState !== "idle";
            this.#hold = this.#start = null;
            this.#hide();
            if (!wasOn) return;
            if (!this.#isOver) this.#finished.reject(new DOMException("The animation was canceled", "AbortError"));
            this.#isOver = false;
            this.#promise();
            this.#tell("cancel", null);
        }
        persist() { this.replaceState = "persisted"; }
        commitStyles() {
            const target = this.#effect?.target;
            if (!target) return;
            const styles = getComputedStyle(target);
            for (const name of new Set(this.#effect.getKeyframes().flatMap((frame) => Object.keys(frame)))) {
                if (!NOT_STYLES.has(name)) target.style.setProperty(cssName(name), styles.getPropertyValue(cssName(name)));
            }
        }
        #tell(type, currentTime) {
            queueMicrotask(() => {
                const event = new AnimationPlaybackEvent(type, { currentTime, timelineTime: now() });
                this.dispatchEvent(event);
            });
        }
        #hide() {
            const target = this.#effect?.target;
            if (!running.get(target)?.delete(this)) return;
            if (!running.get(target).size) running.delete(target);
            show(target);
        }
        /** The animation is over. What it shows only goes away after scripts have heard of it. */
        #over(time) {
            clearTimeout(this.#timer);
            this.#hold = time;
            this.#isOver = true;
            const { fill } = this.#effect?.getComputedTiming() ?? {};
            const stays = this.#rate > 0 ? /forwards|both/.test(fill) : /backwards|both/.test(fill);
            this.#update(true);
            this.#finished.resolve(this);
            this.#tell("finish", time);
            if (stays) return;
            const end = () => { if (this.#isOver) this.#hide(); };
            queueMicrotask(() => queueMicrotask(() => queueMicrotask(end)));
        }
        /** Sets when to look again, and shows the animation as it is now. */
        #update(isElsewhere) {
            clearTimeout(this.#timer);
            const target = this.#effect?.target;
            const time = this.currentTime;
            if (time === null) return;
            if (this.#start !== null && this.#rate && !this.#isOver) {
                const left = this.#rate > 0 ? (this.#end - time) / this.#rate : time / -this.#rate;
                if (left <= 0) return void this.#over(this.#rate > 0 ? this.#end : 0);
                if (left < 2 ** 31) this.#timer = setTimeout(() => this.#over(this.#rate > 0 ? this.#end : 0), left);
            }
            if (!target || this.#effect.pseudoElement) return;
            if (isElsewhere) this.#turn++;
            if (!running.has(target)) running.set(target, new Set());
            running.get(target).add(this);
            show(target);
        }
        #style() {
            const timing = this.#effect.getComputedTiming();
            const frames = written(this.#effect.getKeyframes(), timing.easing);
            if (!frames) return "";
            const name = tools.keyframes(frames) + (this.#turn % 2 ? "a" : "b");
            const speed = Math.abs(this.#rate) || 1;
            const isBack = this.#rate < 0;
            const turned = { normal: "reverse", reverse: "normal", alternate: "alternate-reverse", "alternate-reverse": "alternate" };
            const direction = isBack ? turned[timing.direction] : timing.direction;
            const time = this.currentTime;
            // The engine counts from the moment it hears of an animation.
            const delay = (isBack ? time - timing.delay - timing.activeDuration : timing.delay - time) / speed;
            const count = timing.iterations === Infinity ? "infinite" : timing.iterations;
            // It keeps its last look until its end is told, so that nothing flickers.
            const fill = /backwards|both/.test(timing.fill) ? "both" : "forwards";
            const isStill = this.#start === null || !this.#rate;
            return `${name} ${timing.duration / speed}ms linear ${delay - timing.iterationStart * timing.duration}ms ${count} ${direction} ${fill} ${isStill ? "paused" : "running"}`;
        }
    }

    const active = (animation) => animation.playState !== "idle";
    for (const [name, value] of Object.entries({ Animation, KeyframeEffect, AnimationEffect: class AnimationEffect {}, AnimationPlaybackEvent, AnimationTimeline, DocumentTimeline })) add(name, value);
    Object.setPrototypeOf(KeyframeEffect.prototype, AnimationEffect.prototype);
    Object.setPrototypeOf(KeyframeEffect, AnimationEffect);
    for (const kind of [Animation, KeyframeEffect, AnimationTimeline, DocumentTimeline, AnimationPlaybackEvent]) Object.defineProperty(kind.prototype, Symbol.toStringTag, { value: kind.name, configurable: true });
    const timeline = new DocumentTimeline();
    Object.defineProperty(document, "timeline", { get: () => timeline, configurable: true, enumerable: true });
    Object.defineProperties(Element.prototype, {
        animate: {
            value: function animate(keyframes, options) {
                const animation = new Animation(new KeyframeEffect(this, keyframes, options), options?.timeline ?? timeline);
                if (options?.id !== undefined) animation.id = String(options.id);
                animation.play();
                return animation;
            },
            writable: true, enumerable: true, configurable: true,
        },
        getAnimations: {
            value: function getAnimations({ subtree = false } = {}) {
                return [...running].flatMap(([element, animations]) => element === this || (subtree && this.contains(element)) ? [...animations].filter(active) : []);
            },
            writable: true, enumerable: true, configurable: true,
        },
    });
    document.getAnimations = () => [...running.values()].flatMap((animations) => [...animations].filter(active));
    }
