// Run with `gjs -m extension/tests/format.test.js`.

import System from 'system';

import * as Format from '../lib/format.js';

const t = {gettext: text => text, ngettext: (one, many, n) => n === 1 ? one : many, pgettext: (_context, text) => text};
let failures = 0;

function test(name, body) {
    try {
        body();
        print(`ok ${name}`);
    } catch (error) {
        failures++;
        print(`FAILED ${name}: ${error.message}`);
    }
}

function equal(actual, expected) {
    const [a, b] = [JSON.stringify(actual), JSON.stringify(expected)];
    if (a !== b)
        throw new Error(`${a} is not ${b}`);
}

const vpn = (health, managed = true) => ({id: 'a', name: 'Office', managed, health});
const tailscale = {profiles: [{id: 'w', label: 'WORK'}, {id: 'h', label: 'HOME'}]};
const rule = (target, addresses = [], state = 'via-vpn', cause = null) =>
    ({id: 1, target, vpn: 'a', addresses, state, cause});

test('the icon sums everything up', () => {
    const icon = (vpns, rules = []) => Format.iconFor({vpns, rules});
    equal(Format.iconFor(null), 'disconnected');
    equal(icon([]), 'disconnected');
    equal(icon([vpn('healthy')]), 'connected');
    equal(icon([{...vpn('healthy'), carries_all: true}]), 'everything');
    equal(icon([vpn('off')]), 'disconnected');
    equal(icon([vpn('connecting')]), 'disconnected');
    equal(icon([vpn('healthy'), vpn('off')]), 'degraded');
    equal(icon([vpn('healthy'), vpn('off', false)]), 'connected');
    for (const health of ['unresponsive', 'auth-failed', 'needs-auth'])
        equal(icon([vpn(health)]), 'degraded');
    equal(icon([vpn('healthy')], [rule('a.example.com', [], 'error')]), 'degraded');
    equal(icon([vpn('healthy')], [rule('a.example.com', [], 'shadowed')]), 'connected');
});

test('targets lose the prefix of a single address', () => {
    equal(Format.targetText(rule('203.0.113.7/32')), '203.0.113.7');
    equal(Format.targetText(rule('2001:db8::1/128')), '2001:db8::1');
    equal(Format.targetText(rule('203.0.113.0/24')), '203.0.113.0/24');
    equal(Format.targetText(rule('*.example.com')), '*.example.com');
});

test('addresses are summed up', () => {
    equal(Format.ruleSummary(rule('a.example.com', ['203.0.113.7']), t), '203.0.113.7');
    equal(Format.ruleSummary(rule('*.example.com', ['203.0.113.7', '203.0.113.8', '203.0.113.9']), t), '3 addresses');
    equal(Format.ruleSummary(rule('*.example.com'), t), '');
    equal(Format.ruleSummary(rule('203.0.113.7/32', ['203.0.113.7']), t), '');
});

test('every state of a rule has a word and an icon of its own', () => {
    const states = ['disabled', 'via-vpn', 'via-tailscale', 'standby', 'direct', 'pending', 'conflict', 'shadowed', 'error'];
    const shown = states.map(state => Format.ruleState(
        {...rule('a.example.com', [], state, {kind: 'vpn-missing'}), tailscale: state === 'standby' ? 'h' : 'w'},
        {vpns: [vpn('off')], tailscale}, t));
    equal(new Set(shown.map(s => s.label)).size, states.length);
    // Both ways of being fine look the same.
    equal(new Set(shown.map(s => s.icon)).size, states.length - 1);
    equal(shown[1].label, 'Office');
    equal(shown[2].label, 'Tailscale · WORK');
    equal(shown[3].label, 'Tailscale · HOME');
    equal(shown[4].explanation, null);
    equal(shown[6].explanation, 'Its VPN no longer exists');
    equal(Format.ruleState(rule('a.example.com'), {vpns: []}, t).label, 'missing VPN');
});

test('every cause is explained', () => {
    const text = cause => Format.causeText(cause, t);
    const causes = [
        {kind: 'earlier-rule', target: 'a.example.com', vpn: 'Office'},
        {kind: 'too-many-addresses'},
        {kind: 'local-address', address: '192.0.2.1'},
        {kind: 'vpn-missing'},
        {kind: 'tailscale'},
        {kind: 'exit-node', node: 'server'},
        {kind: 'other-interface', address: '192.0.2.1', interface: 'eth0'},
        {kind: 'no-route', address: '192.0.2.1'},
        {kind: 'tailscale-address'},
        {kind: 'tailscale-missing'},
        {kind: 'profile-missing'},
        {kind: 'tailscale-login'},
        {kind: 'tailscale-off'},
        {kind: 'other-account', wanted: 'HOME', in_use: 'WORK'},
        {kind: 'out-of-reach', address: '100.64.0.9'},
    ];
    equal(new Set(causes.map(text)).size, causes.length);
    equal(causes.map(text).filter(line => !line || line.includes('%s')), []);
    equal(text(causes[0]), 'a.example.com already sends the same addresses through Office');
    equal(text(causes[6]), '192.0.2.1 leaves through eth0');
    equal(text(null), null);
});

test('names are never taken as patterns', () => {
    const strange = {...vpn('off'), name: '$& %s'};
    equal(Format.ruleState(rule('a.example.com'), {vpns: [strange]}, t).label, '$& %s');
    equal(Format.causeText({kind: 'earlier-rule', target: 'a.example.com', vpn: '$& %s'}, t),
        'a.example.com already sends the same addresses through $& %s');
    equal(Format.noticeText({kind: 'vpn-lost', name: '$1'}, t).title, '$1 is down');
});

test('switches follow the state', () => {
    const on = health => Format.vpnState(vpn(health), t).on;
    equal(['off', 'connecting', 'disconnecting', 'needs-auth', 'healthy', 'unresponsive', 'auth-failed'].map(on),
        [false, true, false, true, true, true, false]);
    const shown = (state, exit_node = null) => Format.tailscaleState({state, exit_node}, t);
    equal([shown('stopped').on, shown('stopping').on], [false, false]);
    const line = (...args) => Format.ruleLine(rule(...args), {vpns: [vpn('off')]}, t);
    equal(line('a.example.com', ['203.0.113.7']), 'Office · 203.0.113.7');
    equal(line('a.example.com', ['203.0.113.7'], 'direct'), 'Direct · 203.0.113.7');
    equal(line('203.0.113.0/24'), 'Office');
    equal(shown('running').label, 'Connected');
    equal(shown('running', 'server').label, 'All traffic goes through server');
});

test('every error has its own text', () => {
    const codes = ['Invalid', 'Forbidden', 'OnlyTailscale', 'TailscaleRange', 'Duplicate', 'UnknownVpn', 'UnknownRule', 'UnknownProfile',
        'NothingToUndo', 'NotManaged', 'NotAllowed', 'NeedsConfirmation', 'NotRunning', 'Storage', 'Network',
        'Tailscale', 'Service', 'Internal'];
    equal(new Set(codes.map(code => Format.errorText({code}, t))).size, codes.length);
    equal(Format.errorText({code: 'New'}, t), Format.errorText({code: 'Internal'}, t));
});

test('every change of the history is explained', () => {
    const actions = ['rule-add', 'rule-remove', 'rule-undo', 'rule-enable', 'rule-disable', 'vpn-on', 'vpn-off',
        'vpn-set', 'traffic-all', 'traffic-chosen', 'notifications-on', 'notifications-off', 'config-apply', 'tailscale-on', 'tailscale-off',
        'tailscale-switch', 'tailscale-connect', 'on-demand-on', 'on-demand-off'];
    const titles = actions.map(action => Format.activityText({action, detail: '$& X', origin: 'mcp'}, t).title);
    equal(new Set(titles).size, actions.length);
    equal(titles.filter(title => title.includes('%s')), []);
    equal(titles[0], 'Added $& X');
    equal(Format.activityText({action: 'new-one', detail: 'X', origin: 'x'}, t),
        {title: 'new-one X', icon: 'dialog-question-symbolic', origin: 'Another program'});
});

test('times are rounded down', () => {
    equal([0, 59, 60, 3599, 3600, 86399, 86400, 200000].map(seconds => Format.agoText(seconds, t)),
        ['Just now', 'Just now', '1 minute ago', '59 minutes ago', '1 hour ago', '23 hours ago', '1 day ago',
            '2 days ago']);
});

test('unknown notices are ignored', () => {
    equal(Format.noticeText({kind: 'something-new', name: 'Office'}, t), null);
});

test('a destination can use a VPN or a Tailscale account', () => {
    const ways = Format.waysOut({vpns: [vpn('off'), {...vpn('off', false), id: 'b'}], tailscale});
    equal(ways.map(way => way.key), ['vpn:a', 'tailscale:w', 'tailscale:h']);
    equal(ways.map(way => way.label), ['Office', 'Tailscale · WORK', 'Tailscale · HOME']);
    equal(Format.waysOut({vpns: [], tailscale: null}), []);
    equal(Format.warningText(ways[0], t) !== Format.warningText(ways[1], t), true);
});

test('a notice about Tailscale says what is at stake', () => {
    const notice = {kind: 'tailscale-needed', name: 'HOME', destination: 'app.example.org', profile: 'h'};
    const off = Format.noticeText(notice, t);
    equal([off.title, off.body, off.button], ['app.example.org needs Tailscale', 'It works with HOME.', 'Turn on']);
    const other = Format.noticeText({...notice, in_use: 'WORK'}, t);
    equal([other.body, other.button], ['It works with HOME. Changing cuts the connections of WORK.', 'Change']);
    equal(Format.noticeText({...notice, kind: 'tailscale-on'}, t).body, 'app.example.org goes through HOME.');
});

if (failures > 0)
    System.exit(1);
