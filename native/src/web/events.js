    // --- Events that scripts make themselves ---------------------------------
    // The engine makes its own events for real clicks and keys. Both kinds share
    // one prototype, so each function here has to work for both.
    const state = new WeakMap();
    const native = Object.getOwnPropertyDescriptors(nativeEvent);
    function Event(type, init = {}) {
        if (!new.target) throw new TypeError("An event needs new");
        if (arguments.length === 0) throw new TypeError("An event needs a type");
        state.set(this, { target: null, current: null, phase: 0, path: [], stopped: false, stoppedNow: false, prevented: false });
        this.type = String(type);
        this.bubbles = Boolean(init?.bubbles);
        this.cancelable = Boolean(init?.cancelable);
        this.composed = Boolean(init?.composed);
        this.isTrusted = false;
        this.timeStamp = performance.now();
    }
    Object.assign(Event, { NONE: 0, CAPTURING_PHASE: 1, AT_TARGET: 2, BUBBLING_PHASE: 3 });
    Event.prototype = nativeEvent;
    /** For objects outside the page whose events also go to another object. */
    const parents = new WeakMap();
    /** What `shadow.js` knows, once the page has a shadow tree. */
    let shadows = null;
    /** Tells slots about their new contents. */
    let settle = () => {};
    const pathFrom = (target, composed) => {
        const path = [target];
        const next = (node) => parents.get(node) ?? (shadows ? shadows.next(node, target, composed) : node.parentNode);
        for (let node = next(target); node; node = next(node)) path.push(node);
        if (path.at(-1) === document) path.push(globalThis);
        return path;
    };
    Object.defineProperties(nativeEvent, Object.getOwnPropertyDescriptors({
        constructor: Event,
        get target() { return state.get(this)?.target; },
        get srcElement() { return state.get(this)?.target; },
        get currentTarget() { return state.get(this)?.current; },
        get eventPhase() { return state.get(this)?.phase; },
        get defaultPrevented() { return state.get(this)?.prevented ?? native.defaultPrevented.get.call(this); },
        get returnValue() { return !this.defaultPrevented; },
        set returnValue(value) { if (!value) this.preventDefault(); },
        get cancelBubble() { return state.get(this)?.stopped ?? false; },
        set cancelBubble(value) { if (value) this.stopPropagation(); },
        composedPath() {
            const path = state.get(this)?.path ?? pathFrom((shadows && trees.origin(this)) || this.target, this.composed);
            return shadows ? shadows.visible(path, this.currentTarget) : [...path];
        },
        preventDefault() {
            const own = state.get(this);
            if (!own) native.preventDefault.value.call(this);
            else if (this.cancelable) own.prevented = true;
        },
        stopPropagation() {
            const own = state.get(this);
            if (own) own.stopped = true;
            else native.stopPropagation.value.call(this);
        },
        stopImmediatePropagation() {
            const own = state.get(this);
            if (own) own.stopped = own.stoppedNow = true;
            else native.stopImmediatePropagation.value.call(this);
        },
        initEvent(type, bubbles = false, cancelable = false) {
            this.type = String(type);
            this.bubbles = Boolean(bubbles);
            this.cancelable = Boolean(cancelable);
        },
    }));
    add("Event", Event);
    const kind = (name, parent, fields) => {
        const made = { [name]: class extends parent {
            constructor(type, init = {}) {
                super(type, init);
                for (const key of Object.keys(fields)) this[key] = init?.[key] ?? fields[key];
            }
        } }[name];
        add(name, made);
        return made;
    };
    const keys = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
    const Custom = kind("CustomEvent", Event, { detail: null });
    Custom.prototype.initCustomEvent = function (type, bubbles, cancelable, detail) {
        this.initEvent(type, bubbles, cancelable);
        this.detail = detail ?? null;
    };
    const Ui = kind("UIEvent", Event, { detail: 0, view: null });
    const Mouse = kind("MouseEvent", Ui, {
        ...keys, button: 0, buttons: 0, clientX: 0, clientY: 0, pageX: 0, pageY: 0, screenX: 0, screenY: 0,
        offsetX: 0, offsetY: 0, movementX: 0, movementY: 0, relatedTarget: null,
    });
    kind("PointerEvent", Mouse, { pointerId: 0, pointerType: "", width: 1, height: 1, pressure: 0, isPrimary: false });
    kind("WheelEvent", Mouse, { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 });
    kind("KeyboardEvent", Ui, { ...keys, key: "", code: "", location: 0, repeat: false, isComposing: false, keyCode: 0, which: 0 });
    kind("InputEvent", Ui, { data: null, inputType: "", isComposing: false });
    kind("CompositionEvent", Ui, { data: "" });
    kind("FocusEvent", Ui, { relatedTarget: null });
    kind("SubmitEvent", Event, { submitter: null });
    kind("MessageEvent", Event, { data: null, origin: "", lastEventId: "", source: null, ports: [] });
    kind("ErrorEvent", Event, { message: "", filename: "", lineno: 0, colno: 0, error: null });
    kind("ProgressEvent", Event, { lengthComputable: false, loaded: 0, total: 0 });
    kind("StorageEvent", Event, { key: null, oldValue: null, newValue: null, url: "", storageArea: null });
    kind("PopStateEvent", Event, { state: null });
    kind("HashChangeEvent", Event, { oldURL: "", newURL: "" });
    kind("AnimationEvent", Event, { animationName: "", elapsedTime: 0, pseudoElement: "" });
    kind("TransitionEvent", Event, { propertyName: "", elapsedTime: 0, pseudoElement: "" });
    kind("PageTransitionEvent", Event, { persisted: false });
    kind("CloseEvent", Event, { code: 0, reason: "", wasClean: false });
    kind("PromiseRejectionEvent", Event, { promise: null, reason: undefined });

    const listeners = new WeakMap();
    const isCapture = (options) => Boolean(options && typeof options === "object" ? options.capture : options);
    const remember = (target, type, callback, options) => {
        if (!callback || options?.signal?.aborted) return null;
        let types = listeners.get(target);
        if (!types) listeners.set(target, (types = new Map()));
        const list = types.get(type) ?? [];
        const capture = isCapture(options);
        if (list.some((entry) => entry.callback === callback && entry.capture === capture)) return null;
        const entry = { callback, capture, once: Boolean(options?.once), native: callback };
        types.set(type, [...list, entry]);
        options?.signal?.addEventListener("abort", () => target.removeEventListener(type, callback, capture));
        return entry;
    };
    const forget = (target, type, callback, options) => {
        const types = listeners.get(target);
        const capture = isCapture(options);
        const entry = types?.get(type)?.find((entry) => entry.callback === callback && entry.capture === capture);
        if (entry) types.set(type, types.get(type).filter((other) => other !== entry));
        return entry;
    };
    // A worker's page hears about errors in the order in which things happened.
    const complain = (error) => {
        if (!worker) return later(() => { throw error; });
        const message = `Uncaught ${error}`;
        const event = new ErrorEvent("error", { message, error, cancelable: true });
        if (dispatch(globalThis, event)) tell("failed", { message });
    };
    const run = (callback, target, event) => {
        try {
            if (typeof callback === "function") callback.call(target, event);
            else callback.handleEvent(event);
        } catch (error) {
            const own = state.get(event);
            if (own) own.threw = true;
            if (event.type === "error") later(() => { throw error; });
            else complain(error);
        }
    };
    // Whether an event comes from the browser while no script of the page runs. What promises
    // wait for goes on after each of its listeners then, not after the last one.
    let alone = false;
    const listen = (...about) => {
        const before = alone;
        alone = false;
        run(...about);
        alone = before;
        if (alone) tools.runJobs();
    };
    const call = (target, event, phase, capture) => {
        const own = state.get(event);
        own.current = target;
        own.phase = phase;
        for (const entry of listeners.get(target)?.get(event.type) ?? []) {
            if (own.stoppedNow) return;
            if (entry.capture !== capture) continue;
            if (entry.once) target.removeEventListener(event.type, entry.callback, entry.capture);
            listen(entry.callback, target, event);
        }
        const handler = capture ? null : target[`on${event.type}`];
        if (typeof handler !== "function" || own.stoppedNow) return;
        // The window's own handler for errors is the only one that gets their parts.
        const parts = target === globalThis && event instanceof ErrorEvent;
        listen(parts ? () => {
            const { message, filename, lineno, colno, error } = event;
            if (handler.call(target, message, filename, lineno, colno, error) === true) event.preventDefault();
        } : () => { if (handler.call(target, event) === false) event.preventDefault(); }, target, event);
    };
    const dispatch = (target, event) => {
        const own = state.get(event);
        if (!own) throw new TypeError("dispatchEvent needs an Event");
        const path = pathFrom(target, event.composed);
        own.path = path;
        own.stopped = own.stoppedNow = false;
        // Everyone on the way sees a target in their own tree, which can be themselves.
        const step = (index, capture) => {
            if (own.stopped) return;
            own.target = shadows ? shadows.seenFrom(path[index], target) : target;
            const isTarget = own.target === path[index];
            if (!capture && !isTarget && !event.bubbles) return;
            call(path[index], event, isTarget ? Event.AT_TARGET : capture ? Event.CAPTURING_PHASE : Event.BUBBLING_PHASE, capture);
        };
        for (let index = path.length - 1; index >= 0; index--) step(index, true);
        for (let index = 0; index < path.length; index++) step(index, false);
        own.target = shadows ? shadows.seenFrom(path.at(-1), target) : target;
        own.current = null;
        own.phase = 0;
        return !own.prevented;
    };
    /** Sends an event from the browser itself. Only for when no script of the page runs. */
    const dispatchAlone = (target, event) => {
        const before = alone;
        alone = true;
        try { return dispatch(target, event); } finally { alone = before; }
    };
    // The engine keeps its own list for real clicks and keys. The one above is
    // for events that scripts send.
    const follow = ({ addEventListener, removeEventListener }) => ({
        add(target, type, callback, options) {
            const entry = remember(target, type, callback, options);
            if (!entry) return;
            // The engine only takes functions, and the list above has to know who left.
            if (typeof callback !== "function" || entry.once) {
                entry.native = function (event) {
                    if (entry.once) target.removeEventListener(type, callback, options);
                    if (typeof callback === "function") callback.call(target, event);
                    else callback.handleEvent(event);
                };
            }
            addEventListener.call(target, type, entry.native, options);
        },
        remove(target, type, callback, options) {
            const entry = forget(target, type, callback, options);
            if (entry) removeEventListener.call(target, type, entry.native, options);
        },
    });
    const forNodes = worker ? null : follow(nodeProto);
    const forWindow = follow(globalThis);
    const { isPrototypeOf } = Object.prototype;
    const engineFor = (target) => {
        if (target === globalThis) return forWindow;
        return forNodes && isPrototypeOf.call(nodeProto, target) ? forNodes : null;
    };
    class EventTarget {
        addEventListener(type, callback, options) {
            const target = this ?? globalThis;
            const engine = engineFor(target);
            if (engine) engine.add(target, String(type), callback, options);
            else remember(target, String(type), callback, options);
        }
        removeEventListener(type, callback, options) {
            const target = this ?? globalThis;
            const engine = engineFor(target);
            if (engine) engine.remove(target, String(type), callback, options);
            else forget(target, String(type), callback, options);
        }
        dispatchEvent(event) { return dispatch(this ?? globalThis, event); }
    }
    // Pages look for these functions on `EventTarget`, and some replace them there.
    for (const name of ["addEventListener", "removeEventListener", "dispatchEvent"]) {
        if (!worker) delete nodeProto[name];
        if (worker || !Reflect.deleteProperty(globalThis, name)) globalThis[name] = EventTarget.prototype[name];
    }
    if (!worker) {
        Object.setPrototypeOf(nodeProto, EventTarget.prototype);
        Object.setPrototypeOf(Window.prototype, EventTarget.prototype);
    }
    add("EventTarget", EventTarget);
    if (!worker) {
        document.createEvent = (name) => {
            const type = globalThis[String(name).replace(/^HTMLEvents$|s$/, "")];
            return new (type?.prototype instanceof Event ? type : Event)("");
        };
        extend(elementProto, {
            click() { this.dispatchEvent(new Mouse("click", { bubbles: true, cancelable: true, composed: true })); },
        });
    }

    // --- Stopping things -----------------------------------------------------
    class AbortSignal extends EventTarget {
        aborted = false;
        reason = undefined;
        throwIfAborted() { if (this.aborted) throw this.reason; }
        static abort(reason) {
            const maker = new AbortController();
            maker.abort(reason);
            return maker.signal;
        }
        static timeout(time) {
            const maker = new AbortController();
            setTimeout(() => maker.abort(new DOMException("It took too long", "TimeoutError")), time);
            return maker.signal;
        }
        static any(signals) {
            const maker = new AbortController();
            for (const signal of signals) {
                if (signal.aborted) return AbortSignal.abort(signal.reason);
                signal.addEventListener("abort", () => maker.abort(signal.reason));
            }
            return maker.signal;
        }
    }
    class AbortController {
        signal = new AbortSignal();
        abort(reason = new DOMException("It was stopped", "AbortError")) {
            if (this.signal.aborted) return;
            this.signal.aborted = true;
            this.signal.reason = reason;
            this.signal.dispatchEvent(new Event("abort"));
        }
    }
    add("AbortSignal", AbortSignal);
    add("AbortController", AbortController);

