import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';

const source = readFileSync(new URL('../proxy-apply.js', import.meta.url), 'utf8');

function setup() {
    const ctx = vm.createContext({});
    vm.runInContext(`${source}\nglobalThis.proxyApplyFn = proxyApplyFn;`, ctx);
    return ctx;
}

test('wraps a nested function and passes call context to the handler', () => {
    const ctx = setup();
    vm.runInContext('globalThis.api = { sum(a, b) { return a + b; } };', ctx);
    const seen = [];
    ctx.proxyApplyFn('api.sum', c => { seen.push([...c.callArgs]); return c.reflect() * 10; });
    assert.equal(vm.runInContext('api.sum(2, 3)', ctx), 50);
    assert.deepEqual(seen, [[2, 3]]);
});

test('missing or non-function targets are ignored', () => {
    const ctx = setup();
    vm.runInContext('globalThis.obj = { value: 1 };', ctx);
    ctx.proxyApplyFn('nope.fn', () => assert.fail());
    ctx.proxyApplyFn('obj.value', () => assert.fail());
    assert.equal(vm.runInContext('obj.value', ctx), 1);
});

test('constructors are proxied through construct', () => {
    const ctx = setup();
    vm.runInContext('globalThis.Box = class { constructor(v) { this.v = v; } };', ctx);
    let calls = 0;
    ctx.proxyApplyFn('Box', c => { calls += 1; return c.reflect(); });
    assert.equal(vm.runInContext('new Box(7).v', ctx), 7);
    assert.equal(calls, 1);
});

test('toString hides the proxy, even when wrapped repeatedly', () => {
    const ctx = setup();
    vm.runInContext('globalThis.f = function original() { return 1; };', ctx);
    for (let i = 0; i < 50; i++) ctx.proxyApplyFn('f', c => c.reflect());
    assert.equal(vm.runInContext('f()', ctx), 1);
    assert.match(vm.runInContext('f.toString()', ctx), /function original\(\)/);
    assert.match(vm.runInContext('Function.prototype.toString.toString()', ctx), /\[native code\]/);
});

test('skipToString leaves Function.prototype.toString untouched', () => {
    const ctx = setup();
    const before = vm.runInContext('Function.prototype.toString', ctx);
    vm.runInContext('globalThis.g = () => 2;', ctx);
    ctx.proxyApplyFn('g', c => c.reflect(), { skipToString: true });
    assert.equal(vm.runInContext('Function.prototype.toString', ctx), before);
    assert.equal(vm.runInContext('g()', ctx), 2);
});
