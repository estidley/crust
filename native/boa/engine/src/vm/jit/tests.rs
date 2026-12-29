use super::{FALSE, INT, NULL, OBJECT, THROWN, UNDEFINED, is_counted, is_number, peek};
use crate::{Context, JsObject, JsValue, Source, js_string};
use std::fmt::Write;

/// Runs a script, and describes what it returned or threw.
fn run(code: &str, compiled: bool) -> String {
    let context = &mut Context::default();
    context.set_compiler(compiled);
    let result = match context.eval(Source::from_bytes(code)) {
        Ok(value) if value.as_number() == Some(0.0) => {
            let negative = value.as_number().is_some_and(f64::is_sign_negative);
            if negative { "-0" } else { "0" }.to_owned()
        }
        Ok(value) => value.display().to_string(),
        // Compiled functions aren't listed in what follows the first line.
        Err(error) => format!("error: {error}").lines().next().unwrap().to_owned(),
    };
    assert_eq!(context.vm.frames.len(), 1, "frames were left behind by {code}");
    assert_eq!(context.vm.host_call_depth, 0, "depth is wrong after {code}");
    result
}

/// Checks that compiling a script changes nothing.
#[track_caller]
fn same(code: &str) {
    assert_eq!(run(code, true), run(code, false), "{code}");
}

#[test]
fn values_are_stored_as_expected() {
    assert_eq!(peek(&JsValue::new(5)), INT | 5);
    assert_eq!(peek(&JsValue::new(-1)), INT | 0xFFFF_FFFF);
    assert_eq!(peek(&JsValue::new(false)), FALSE);
    assert_eq!(peek(&JsValue::new(true)), FALSE | 1);
    assert_eq!(peek(&JsValue::null()), NULL);
    assert_eq!(peek(&JsValue::undefined()), UNDEFINED);
    assert_eq!(peek(&JsValue::new(1.5)), 1.5_f64.to_bits());
    assert_eq!(peek(&JsValue::new(f64::NAN)), f64::NAN.to_bits());

    let object = JsValue::new(JsObject::with_null_proto());
    assert_eq!(peek(&object) >> 48, OBJECT >> 48);
    assert!(is_counted(peek(&object)));
    assert!(is_counted(peek(&JsValue::new(js_string!("some text")))));
    assert!(!is_counted(THROWN) && !is_number(THROWN));
    for number in [0.0, -0.0, -1.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(is_number(peek(&JsValue::new(number))));
        assert!(!is_counted(peek(&JsValue::new(number))));
    }
}

#[test]
fn loops_are_compiled() {
    let context = &mut Context::default();
    let code = "(() => { let x = 0; for (let i = 0; i < 5000; i++) x += i; return x })()";
    let sum = context.eval(Source::from_bytes(code)).unwrap();
    assert_eq!(sum, JsValue::new(12_497_500));
    let jit = context.vm.jit.as_ref().unwrap();
    assert!(jit.loops.values().any(|compiled| compiled.entry.is_some()));
}

#[test]
fn functions_are_compiled() {
    let context = &mut Context::default();
    let code = "(() => { function f(n) { return n < 2 ? n : f(n - 1) + f(n - 2) } return f(20) })()";
    let number = context.eval(Source::from_bytes(code)).unwrap();
    assert_eq!(number, JsValue::new(6765));
    let jit = context.vm.jit.as_ref().unwrap();
    assert!(!jit.functions.is_empty());
    assert!(jit.functions.iter().all(|target| !target.given_up.get()));
}

#[test]
fn compiled_conditions_preserve_truthiness_and_short_circuiting() {
    let code = "(() => {
        const values = [0, 1, -2, 0.125, NaN, -0, Infinity, null, undefined,
            false, true, '', 'yes', 0n, 4n, {}, Symbol()];
        let yes = 0, no = 0, and = 0, or = 0;
        for (let i = 0; i < 1700; i++) {
            const value = values[i % 17];
            if (value) yes++;
            if (!value) no++;
            value && and++;
            value || or++;
        }
        return [yes, no, and, or].join();
    })()";
    for compiled in [false, true] {
        assert_eq!(run(code, compiled), r#""900,800,900,800""#);
    }
    same("(() => {
        let sum = 0;
        for (let i = 0; i < 1000; i++) {
            const value = (i % 3) * -0.5;
            if (value || null) sum += i;
        }
        return sum;
    })()");
}

#[test]
fn numbers_grow() {
    same("(() => { let x = 1; for (let i = 0; i < 3000; i++) x += x / 100; return x })()");
    same("(() => { let x = 2147480000; for (let i = 0; i < 9000; i++) x++; return x })()");
    same("(() => { let x = -2147480000; for (let i = 0; i < 9000; i++) x--; return x })()");
    same("(() => { let x = 1; for (let i = 0; i < 2000; i++) x *= -3; return x })()");
    same("(() => { let x = 5; for (let i = 0; i < 2000; i++) x = (x * 48271) % 2147483647; return x })()");
    same("(() => { let x = 0; for (let i = 0; i < 2000; i++) { x = x * 31 + i | 0 } return x })()");
    same("(() => { let x = 0; for (let i = 0; i < 2000; i++) { x ^= i << 25; x += x >>> 3 } return x })()");
}

#[test]
fn zero_keeps_its_sign() {
    same("(() => { let x = 0, y; for (let i = 0; i < 900; i++) y = x * -i; return y })()");
    same("(() => { let y, z = 0; for (let i = 0; i < 900; i++) { y = -z; } return y })()");
    same("(() => { let y; for (let i = -900; i < 1; i++) y = i % 3; return y })()");
    same("(() => { let y; for (let i = -900; i < 1; i++) y = i % 9; return 1 / y })()");
    same("(() => { let y; for (let i = 0; i < 900; i++) y = 1 / (i * 0 * -1); return y })()");
}

#[test]
fn remainders_are_exact() {
    for divisor in [1, 2, 3, 5, 7, 10, 641, 30011, 65535, 1_000_003, 1_073_741_825, 2_147_483_647] {
        same(&format!(
            "(() => {{ let x = 0; for (let i = 0; i < 4000; i++) {{
                x = (x * 31 + (i * 536861 % {divisor}) + (2147483647 - i) % {divisor}) | 0;
            }} return x }})()"
        ));
    }
    same("(() => { let x = 0; for (let i = 0; i < 900; i++) x += 7 % (i % 4); return x })()");
    same("(() => { let x = 0; for (let i = 0; i < 900; i++) x += (i - 450.5) % 7; return x })()");
}

#[test]
fn kinds_change() {
    same("(() => { let x = 0; for (let i = 0; i < 900; i++) { if (i == 700) x = 'a'; x += 1 } return x })()");
    same("(() => { let x; for (let i = 0; i < 900; i++) { x = i % 3 ? i : i % 2 ? 'b' : null } return x })()");
    same("(() => { let x = 0, o = { valueOf() { return 2 } }; for (let i = 0; i < 900; i++) x += i > 500 ? o : 1; return x })()");
    same("(() => { let n = 0; for (let i = 0; i < 900; i++) { if (!(i & 7)) n++; if (i % 5 == 2 && n) n += 0.5 } return n })()");
    same("(() => { let x = true, n = 0; for (let i = 0; i < 900; i++) { x = !x; if (x) n++ } return n + '' + x })()");
    same("(() => { let x = NaN, n = 0; for (let i = 0; i < 900; i++) { if (x == x) n++; if (x < i) n++; if (!(x >= i)) n += 2 } return n })()");
}

#[test]
fn objects_stay_whole() {
    same("(() => { const a = []; for (let i = 0; i < 2000; i++) a.push(i * 2); return a.length + a[1999] })()");
    same("(() => { const a = [3, 1, 2]; let s = 0; for (let i = 0; i < 2000; i++) { a[i % 3] += i; s += a[2] } return s + '' + a })()");
    same("(() => { const o = { n: 0 }; for (let i = 0; i < 2000; i++) { o.n = o.n + 1; o['k' + i % 4] = i } return JSON.stringify(o) })()");
    same("(() => { let o; for (let i = 0; i < 2000; i++) o = { o: i % 9 ? o : null, i }; return JSON.stringify(o) })()");
    same("(() => { let s = ''; for (let i = 0; i < 2000; i++) s += i.toString(36); return s.split('a').length + s })()");
    same("(() => { const f = []; for (let i = 0; i < 700; i++) f.push(() => i); return f[5]() + f[650]() })()");
}

#[test]
fn builtin_functions_are_called() {
    same("(() => { const a = []; let n = 0; for (let i = 0; i < 900; i++) n += a.push(i, i / 2); return n + '' + a })()");
    same("(() => { const a = []; for (let i = 0; i < 900; i++) a.push(); return a.length })()");
    same("(() => { const a = Object.freeze([1]); try { for (let i = 0; i < 900; i++) a.push(i) } catch (e) { return e.name + a } })()");
    same("(() => { const o = { length: 3 }; for (let i = 0; i < 900; i++) Array.prototype.push.call(o, i); return JSON.stringify(o) })()");
    same("(() => { const o = { push: [].push, length: 1 }; for (let i = 0; i < 900; i++) o.push(i); return JSON.stringify(o) })()");
    same("(() => { let s = ''; for (let i = -500; i < 500; i++) s += i.toString(2 + (i & 31)) + i.toString() + i.toString(undefined) + (i / 8).toString(3); return s })()");
    same("(() => { let s = ''; try { for (let i = 0; i < 900; i++) s += i.toString(i < 800 ? 36 : 37) } catch (e) { s += e.name } return s })()");
}

#[test]
fn properties_are_read() {
    same("(() => { const o = { a: 1, get b() { return this.a++ } }; let n = 0; for (let i = 0; i < 900; i++) n += o.a + o.b; return n })()");
    same("(() => { class A { get x() { return 2 } y() { return 3 } } const o = new A; let n = 0; for (let i = 0; i < 900; i++) n += o.x + o.y(); return n })()");
    same("(() => { const all = [{ a: 1 }, { b: 2, a: 3 }, [4], 5, 'six', true, 7.5]; let s = ''; for (let i = 0; i < 900; i++) s += all[i % 7].a + ','; return s })()");
    same("(() => { const o = { a: 1 }; let s = ''; for (let i = 0; i < 900; i++) { if (i === 600) delete o.a; if (i === 700) Object.setPrototypeOf(o, { a: 9 }); s += o.a } return s })()");
    same("(() => { let s = ''; for (let i = 0; i < 900; i++) { if (i === 600) Number.prototype.z = 4; s += i.z } delete Number.prototype.z; return s })()");
    same("(() => { let o = { a: { a: null } }; o.a.a = o; let n = 0; for (let i = 0; i < 901; i++) o = o.a; return 'a' in o.a })()");
    same("(() => { const all = [{ a: 1 }, null]; let n = 0; try { for (let i = 0; i < 900; i++) n += all[i >> 9].a } catch (e) { return n + e.message } })()");
}

#[test]
fn properties_are_written() {
    same("(() => { const o = { a: 1, set b(v) { this.a += v } }; for (let i = 0; i < 900; i++) { o.a = i; o.b = 2 } return o.a })()");
    same("(() => { class V { constructor(x, y) { this.x = x; this.y = y } } let s = 0; for (let i = 0; i < 900; i++) { const v = new V(i, 2); s += v.x * v.y } return s + JSON.stringify(new V(1, 2)) })()");
    same("(() => { let s = ''; for (let i = 0; i < 900; i++) { const o = {}; o.b = i; o.a = 2; if (i % 300 == 0) s += JSON.stringify(Object.getOwnPropertyDescriptors(o)) } return s })()");
    same("(() => { class A { } let s = ''; for (let i = 0; i < 900; i++) { if (i === 600) Object.defineProperty(A.prototype, 'x', { set(v) { this.y = v + 1 }, configurable: true }); const a = new A; a.x = i; if (i % 100 == 0) s += JSON.stringify(a) } return s })()");
    same("(() => { class A { } class B extends A { } let s = ''; for (let i = 0; i < 900; i++) { if (i === 600) Object.defineProperty(A.prototype, 'x', { value: 5, writable: false }); const b = new B; try { b.x = i } catch { } if (i % 100 == 0) s += b.x + ',' } return s })()");
    same("(() => { 'use strict'; class A { } let s = ''; for (let i = 0; i < 900; i++) { const a = new A; if (i > 700) Object.preventExtensions(a); try { a.x = i } catch (e) { s += e.name[0] } if (i % 100 == 0) s += a.x } return s })()");
    same("(() => { class A { } class B extends A { } let s = ''; for (let i = 0; i < 900; i++) { if (i === 600) Object.setPrototypeOf(B.prototype, { set x(v) { this.z = v } }); const b = new B; b.x = i; if (i % 100 == 0) s += JSON.stringify(b) } return s })()");
    same("(() => { let s = ''; const log = []; for (let i = 0; i < 900; i++) { let o = Object.create(null); if (i % 2) o = new Proxy(o, { set(t, k, v) { log.push(k); t[k] = v * 2; return true } }); o.x = i; if (i % 99 == 0) s += o.x + ',' } return s + log.length })()");
    same("(() => { let s = ''; for (let i = 0; i < 900; i++) { const o = {}; o.x = 1; if (i % 3 == 0) delete o.x; o.x = i; o.x = o.x + 1; if (i % 100 == 0) s += JSON.stringify(o) } return s })()");
    same("(() => { const o = Object.freeze({ x: 1 }); for (let i = 0; i < 900; i++) o.x = i; return o.x })()");
    same("(() => { let s = ''; for (let i = 0; i < 900; i++) { const o = [{}, [], () => 1, new Date(0), /a/][i % 5]; o.name2 = i; if (i % 91 == 0) s += o.name2 + ',' } return s })()");
}

#[test]
fn elements_are_read_and_written() {
    for kind in ["Int8", "Uint8", "Uint8Clamped", "Int16", "Uint16", "Int32", "Uint32", "Float32", "Float64"] {
        same(&format!("(() => {{ const a = new {kind}Array(16); let n = 0; for (let i = -900; i < 900; i++) {{ a[i & 15] = i * 1.5; n += a[(i + 3) & 15] }} return n + ':' + a }})()"));
    }
    same("(() => { const a = new BigInt64Array(4); for (let i = 0; i < 900; i++) a[i & 3] += BigInt(i); return a.join() })()");
    same("(() => { const a = new Uint8Array(4); let s = ''; for (let i = 0; i < 900; i++) { a[i] = i; if (i < 9) s += a[i] + ',' } return s + a.length + Object.keys(a) })()");
    same("(() => { const a = new Float32Array(4); let s = ''; for (let i = 0; i < 900; i++) { a[i & 3] = i % 2 ? '7' : { valueOf() { return i } }; a[-1] = 3; a[1.5] = 4; s += a[i & 3] + '' + a[-1] + a[1.5] } return s })()");
    same("(() => { const b = new ArrayBuffer(16), a = new Float32Array(b, 4, 2), c = new Uint8Array(b); for (let i = 0; i < 900; i++) a[i % 3] = i; return c.join() })()");
    same("(() => { const a = [1, 2, 3]; for (let i = 0; i < 900; i++) { a[i % 5] = i; a[2] = 'x' + i } return JSON.stringify(a) })()");
    same("(() => { const a = [1, , 3]; let s = ''; Array.prototype[1] = 'p'; for (let i = 0; i < 900; i++) s += a[i % 5]; delete Array.prototype[1]; return s })()");
    same("(() => { const a = Object.freeze([1, 2]); for (let i = 0; i < 900; i++) a[i & 1] = i; return a + '' })()");
    same("(() => { 'use strict'; const a = Object.freeze([1, 2]); let n = 0; for (let i = 0; i < 900; i++) try { a[i & 1] = i } catch { n++ } return n })()");
    same("(() => { const o = { 3: 'c', get 4() { return 'g' } }; let s = ''; for (let i = 0; i < 900; i++) { o[i & 3] = i; s += o[i & 7] } return s })()");
    same("(() => { const s = 'hello'; let n = ''; for (let i = 0; i < 900; i++) n += s[i % 7]; return n })()");
}

#[test]
fn mathematics_is_exact() {
    same("(() => { let n = 0; for (let i = -900; i < 900; i++) { n += Math.sin(i) * Math.cos(i / 7) + Math.sqrt(Math.abs(i)) + Math.floor(i / 3) + Math.round(i / 4) + Math.max(i, 3) + Math.min(i, 3, -i) + Math.atan2(i, 3) + Math.pow(1.01, i) + Math.hypot(i, 1, 2, 3, 4) } return n })()");
    same("(() => { let s = ''; for (let i = 0; i < 900; i++) s += Math.floor(i % 2 ? '7.5' : { valueOf() { return i + .5 } }) + '' + Math.max() + 1 / Math.ceil(-.5) + Math.abs(); return s })()");
    same("(() => { let n = 0; for (let i = 0; i < 900; i++) try { Math.cos(i < 800 ? i : 1n) } catch (e) { n += e.message.length } return n })()");
    same("(() => { let s = ''; for (let i = 0; i < 900; i++) { if (i == 700) Math.trunc = (x) => 'own' + x; s += Math.trunc(i / 2) } return s })()");
}

#[test]
fn errors_are_caught() {
    same("(() => { let n = 0; for (let i = 0; i < 900; i++) { try { if (i % 3 == 0) throw i; n++ } catch (e) { n += e } } return n })()");
    same("(() => { let n = 0; for (let i = 0; i < 900; i++) { try { null.x } catch (e) { n += e.message.length } finally { n++ } } return n })()");
    same("(() => { let n = 0; function f(i) { if (i % 5 == 0) throw new Error('no ' + i); return i } for (let i = 1; i < 900; i++) { try { n += f(i) } catch (e) { n += e.message } } return n })()");
    same("(() => { let x = 0; for (let i = 0; i < 900; i++) { x += i; if (i == 800) undefined_variable } return x })()");
    same("(() => { for (let i = 0; i < 900; i++) { if (i == 800) null.x } })()");
    same("var depth = 0; function f(n) { depth++; return f(n + 1) } try { f(0) } catch (e) { e.name + (depth > 100) }");
}

#[test]
fn functions_meet_other_values() {
    let add = "(() => { function f(a, b) { return a - b } let s = 0;";
    same(&format!("{add} for (let i = 0; i < 5000; i++) s += f(i, 1); return s }})()"));
    same(&format!("{add} for (let i = 0; i < 5000; i++) s += f(i, 0.5); return s }})()"));
    same(&format!("{add} for (let i = 0; i < 5000; i++) s += f(i > 3000 ? '7' : i, 1); return s }})()"));
    same(&format!("{add} for (let i = 0; i < 5000; i++) s += f(i); return s }})()"));
    same(&format!("{add} for (let i = 0; i < 5000; i++) s += f(i, 1, i); return s }})()"));
    same(&format!("{add} for (let i = 0; i < 5000; i++) s += f(2147483647, -i); return s }})()"));
    same("(() => { function f(n) { return n < 1 ? 'end' : f(n - 1) } let s; for (let i = 0; i < 3000; i++) s = f(i % 5); return s })()");
    same("(() => { function f(n) { return n < 1 ? f : f(n - 1) } let s; for (let i = 0; i < 3000; i++) s = f(i % 5); return s === f })()");
    same("(() => { function f(n) { return this === undefined ? n : typeof this } let s = ''; for (let i = 0; i < 3000; i++) s = f(i); return s })()");
    same("(() => { 'use strict'; function f(n) { return this ? n : -n } let s = 0; for (let i = 0; i < 3000; i++) s += f.call(i % 2 ? {} : undefined, i); return s })()");
    same("(() => { function f(n) { return arguments.length + n } let s = 0; for (let i = 0; i < 3000; i++) s += f(i, i); return s })()");
    same("(() => { function f(a, b = 3) { return a * b } let s = 0; for (let i = 0; i < 3000; i++) s += f(i); return s })()");
}

#[test]
fn variables_change() {
    same("(() => { let f = n => n < 1 ? 1 : f(n - 1) + 1; const g = f; let s = 0; for (let i = 0; i < 3000; i++) { if (i == 2000) f = n => 100; s += g(3) } return s })()");
    same("(() => { function f(n) { return n < 1 ? 1 : h(n - 1) + 1 } function h(n) { return n < 1 ? 2 : f(n - 1) * 2 } let s = 0; for (let i = 0; i < 3000; i++) s += f(i % 7); return s })()");
    same("(() => { const make = k => { const f = n => n < 1 ? k : f(n - 1); return f }; let s = 0; for (let i = 0; i < 3000; i++) s += make(i)(2); return s })()");
    same("(() => { const make = () => { const f = n => n < 1 ? 1 : f(n - 1) + 1; return f }; const a = make(), b = make(); let s = 0; for (let i = 0; i < 3000; i++) s += a(2) + b(3); return s })()");
    same("function f(n) { return n < 1 ? 1 : f(n - 1) + 1 } function g(c) { eval(c); return (() => f(3))() } let s = 0; for (let i = 0; i < 900; i++) s += g('') + g('var f = () => 5'); s");
}

#[test]
fn deep_calls_fail_the_same() {
    let count = "let d = 0; function f(n) { return n < 1 ? 0 : f(n - 1) + 1 } for (let i = 0; i < 900; i++) f(5);";
    same(&format!("(() => {{ {count} return f(400) }})()"));
    same(&format!(
        "(() => {{ {count} try {{ return f(1e6) }} catch (e) {{ return e.name + f(9) }} }})()"
    ));
}

#[test]
fn sorting_calls_back() {
    let array = "(() => { const a = []; for (let i = 0; i < 2000; i++) a.push(i * 7919 % 1009);";
    same(&format!("{array} return a.sort((p, q) => p - q) + '' }})()"));
    same(&format!("{array} return a.sort((p, q) => q - p) + '' }})()"));
    same(&format!("{array} return a.sort((p, q) => p / 2 - q / 2) + '' }})()"));
    same(&format!("{array} a[9] = undefined; a[5] = '12'; return a.sort((p, q) => p - q) + '' }})()"));
    same(&format!("{array} let n = 0; a.sort((p, q) => {{ n++; return p - q }}); return n + '' + a }})()"));
    same(&format!("{array} try {{ a.sort((p, q) => {{ if (p == 500) throw 'stop'; return p - q }}) }} catch (e) {{ return e + a }} }})()"));
    same(&format!("{array} return a.sort((p, q) => p < q) + '' }})()"));
}

#[test]
fn numbers_are_sorted() {
    let fill = "(() => { const a = []; for (let i = 0; i < 300; i++) a.push(i * 7919 % 101 / 4 - 9);";
    for compare in ["(p, q) => p - q", "(p, q) => q - p", "function (p, q) { return p - q }"] {
        same(&format!("{fill} return a.sort({compare}) + '' }})()"));
        same(&format!("{fill} a[7] = NaN; return a.sort({compare}) + '' }})()"));
        same(&format!("{fill} a[7] = -0; a[8] = 0; a[9] = -0; return a.sort({compare}).map(x => Object.is(x, -0)) + '' }})()"));
        same(&format!("{fill} a[7] = '5'; delete a[8]; return a.sort({compare}) + '' }})()"));
        same(&format!("[5, 1, 4].sort({compare}) + ''"));
    }
    assert_eq!(run("[5, 1, 40].sort((p, q) => p - q) + ''", true), "\"1,5,40\"");
    assert_eq!(run("[5, 1, 40].sort((p, q) => q - p) + ''", true), "\"40,5,1\"");
    assert_eq!(run("[2.5, 1, -40].sort((p, q) => p - q) + ''", true), "\"-40,1,2.5\"");
}

#[test]
fn elements_are_added_by_setting() {
    same("(() => { const a = []; for (let i = 0; i < 900; i++) a[i] = i; a[901] = 1; return a.length + '' + a })()");
    same("(() => { const a = Object.freeze([1]); for (let i = 0; i < 900; i++) a[1] = i; return a.length })()");
    same("(() => { let n = 0; Object.defineProperty(Array.prototype, 3, { set() { n++ }, configurable: true }); const a = []; for (let i = 0; i < 900; i++) a[i] = i; delete Array.prototype[3]; return n + '' + a })()");
}

#[test]
fn generators_continue() {
    same("(() => { function* g() { let x = 0; for (let i = 0; i < 2000; i++) { x += i; if (i % 3 == 0) yield x } } let s = 0; for (const x of g()) s += x; return s })()");
    same("(() => { let s = 0; for (const x of Array.from({ length: 2000 }, (_, i) => i)) { if (x % 2) continue; if (x > 1900) break; s += x } return s })()");
    same("(() => { let s = 0; outer: for (let i = 0; i < 90; i++) { for (let j = 0; j < 90; j++) { if (j > i) continue outer; if (i * j > 4000) break outer; s += i * j } } return s })()");
    same("(() => { let s = 0, i = 0; while (true) { switch (i++ % 4) { case 0: s += 1; break; case 1: s -= 0.5; case 2: s *= 1.001; break; default: if (i > 2000) return s } } })()");
}

/// Compares many small programs that mix all kinds of numbers.
#[test]
fn random_arithmetic() {
    let mut seed = 1_u64;
    let mut random = move |below: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    };
    let values = [
        "0", "1", "-1", "2", "7", "-0", "0.5", "-3.25", "2147483647", "-2147483648", "4294967295",
        "1e10", "NaN", "Infinity", "true", "'3'", "null", "undefined", "65536", "-30011",
    ];
    let binary = [
        "+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>", ">>>", "<", "<=", ">", ">=", "==",
        "===", "!=", "!==", "**",
    ];
    let names = ["a", "b", "c", "i"];
    for program in 0..400 {
        let function = program % 2 == 1;
        let mut code = String::new();
        for name in &names[..3] {
            let value = values[random(values.len() as u64) as usize];
            write!(code, "let {name} = {value}; ").unwrap();
        }
        let mut body = String::new();
        for _ in 0..1 + random(6) {
            let mut operand = || {
                if random(4) == 0 {
                    values[random(values.len() as u64) as usize]
                } else {
                    names[random(4) as usize]
                }
            };
            let (left, right, other) = (operand(), operand(), operand());
            let operator = binary[random(binary.len() as u64) as usize];
            let target = names[random(3) as usize];
            match random(6) {
                0 => write!(body, "if (({left}) {operator} ({right})) {target} = {other}; "),
                1 => write!(body, "{target}{}; ", if random(2) == 0 { "++" } else { "--" }),
                2 => write!(body, "{target} = {}({left}); ", ["-", "~", "!", "+"][random(4) as usize]),
                _ => write!(body, "{target} = ({left}) {operator} ({right}); "),
            }
            .unwrap();
        }
        let code = if function {
            format!(
                "(() => {{ function f(a, b, i) {{ let c = 1; {body} return c }} {code}
                for (let i = 0; i < 1500; i++) {{ c = f(a, b, i - 700) }}
                return [a, b, c, Object.is(c, -0)].join() }})()"
            )
        } else {
            format!(
                "(() => {{ {code} for (let i = -300; i < 700; i++) {{ {body} }}
                return [a, b, c, Object.is(a, -0), Object.is(b, -0), Object.is(c, -0)].join() }})()"
            )
        };
        same(&code);
    }
}
