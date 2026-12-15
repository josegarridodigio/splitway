// Uses the Splitway menu as a person would, inside an isolated GNOME Shell, and
// writes down what it finds. `scripts/test-extension.sh` runs it.

import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import {ExtensionState} from 'resource:///org/gnome/shell/misc/extensionUtils.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

Gio._promisify(Shell.Screenshot.prototype, 'screenshot');
Gio._promisify(Gio.Subprocess.prototype, 'communicate_utf8_async');

const UUID = 'splitway@josegarridodigio.github.io';

const sleep = ms => new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
    resolve();
    return GLib.SOURCE_REMOVE;
}));

async function until(what, condition, ms = 12000) {
    console.log(`step: ${what}`);
    for (let waited = 0; waited < ms; waited += 50) {
        if (condition())
            return;
        await sleep(50);
    }
    throw new Error(`waited in vain for: ${what}`);
}

function check(what, condition) {
    if (!condition)
        throw new Error(`not so: ${what}`);
}

export default class Driver extends Extension {
    enable() {
        this._out = GLib.getenv('SPLITWAY_TEST_OUT');
        this._scenario = GLib.getenv('SPLITWAY_TEST_SCENARIO');
        const scenarios = {full: () => this._full(), fresh: () => this._fresh(), prefs: () => this._prefs()};
        const run = scenarios[this._scenario]();
        run.then(() => this._finish('passed'), error => this._finish(`FAILED: ${error.message}\n${error.stack}`));
    }

    disable() {}

    _finish(result) {
        GLib.file_set_contents(`${this._out}/result`, `${result}\n`);
        global.context.terminate();
    }

    get _indicator() {
        return Main.panel.statusArea[UUID];
    }

    async _shot(name) {
        console.log(`step: picture ${name}`);
        await sleep(400);
        const file = Gio.File.new_for_path(`${this._out}/${name}.png`);
        const stream = file.replace(null, false, Gio.FileCreateFlags.NONE, null);
        await new Shell.Screenshot().screenshot(false, stream);
        stream.close(null);
    }

    _key(symbol) {
        this._keyboard ??= Clutter.get_default_backend().get_default_seat()
            .create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
        const now = GLib.get_monotonic_time();
        this._keyboard.notify_keyval(now, symbol, Clutter.KeyState.PRESSED);
        this._keyboard.notify_keyval(now, symbol, Clutter.KeyState.RELEASED);
    }

    async _open() {
        Main.overview.hide();
        await until('the desktop', () => !Main.overview.visible && !Main.layoutManager._startingUp);
        await until('the button', () => this._indicator);
        // A person cannot click on a button before it is drawn.
        await until('the button to be drawn', () => this._indicator.mapped && this._indicator.has_allocation() &&
            this._indicator.allocation.get_width() > 0);
        this._indicator.menu.open();
        await until('the menu', () => this._indicator.menu.isOpen);
    }

    /** Does something and fails if any of these actors moves or changes size in any frame. */
    async _still(what, actors, action, ms = 1000) {
        const place = actor => [...actor.get_transformed_position(), ...actor.get_transformed_size()].map(Math.round).join();
        const before = actors.map(place);
        const moved = new Set();
        const id = global.stage.connect('after-paint', () => actors.forEach((actor, i) => {
            if (place(actor) !== before[i])
                moved.add(`${actor.accessible_name || actor.label?.text || i}: ${before[i]} -> ${place(actor)}`);
        }));
        await action();
        await sleep(ms);
        global.stage.disconnect(id);
        check(`nothing moves when ${what}: ${[...moved].slice(0, 4).join(' ; ')}`, moved.size === 0);
    }

    /** Opens and closes a list, and fails if what is under it ever jumps instead of following its edge. */
    async _glides(what, list, below) {
        const top = () => below.get_transformed_position()[1];
        const edge = () => list.menu.actor.visible ? list.menu.actor.allocation.get_height() : 0;
        const closed = top();
        for (const open of [true, false]) {
            const steps = [];
            const id = global.stage.connect('after-paint', () => steps.push([top() - closed, edge()]));
            list.setSubmenuShown(open);
            await sleep(600);
            global.stage.disconnect(id);
            const name = `${what} ${open ? 'opens' : 'closes'}`;
            const heights = new Set(steps.map(([, height]) => Math.round(height)));
            check(`it is animated when ${name}: ${[...heights]}`, heights.size > 3);
            const jumps = steps.filter(([moved, height]) => Math.abs(moved - height) > 1);
            check(`nothing jumps when ${name}: ${jumps.slice(0, 6).map(step => step.map(Math.round).join(' for '))}`,
                jumps.length === 0);
        }
    }

    /** Fails if a switch goes back and forth instead of straight to where it was sent. */
    async _straight(what, item, action) {
        const seen = [];
        const id = item.connect('notify::state', () => seen.push(item.state));
        await action();
        await sleep(1200);
        item.disconnect(id);
        check(`the switch goes straight when ${what}: ${seen}`, seen.length === 1);
    }

    async _full() {
        await this._open();
        let indicator = this._indicator;
        let client = indicator._client;
        await until('the state', () => client.status?.rules.length === 5);
        const rows = () => [...indicator._rules._items.values()];
        check('a row for each rule', rows().length === 5);
        check('a switch for the VPN', indicator._vpns.size === 1);
        check('names for screen readers', rows().every(row => row.accessible_name.includes(row.label.text)));
        check('addresses are counted', rows()[1]._state.text.includes('· 3 '));
        await this._shot('menu');

        // By keyboard: write a destination and press Enter.
        indicator._adder._entry.grab_key_focus();
        await sleep(100);
        for (const letter of 'nonsense')
            this._key(Clutter[`KEY_${letter}`]);
        await until('what was typed', () => indicator._adder._entry.text === 'nonsense');
        this._key(Clutter.KEY_Return);
        await until('the problem', () => indicator._adder._problem.visible);
        check('the text stays, to fix it', indicator._adder._entry.text === 'nonsense');
        await this._shot('problem');
        indicator._adder._entry.text = 'https://wiki.example.net/page';
        this._key(Clutter.KEY_Return);
        await until('the new rule', () => rows().length === 6);
        check('only the host is kept', rows()[5].label.text === 'wiki.example.net');
        check('the entry is empty', indicator._adder._entry.text === '');

        // Remove with the keyboard, and undo.
        const second = rows()[1];
        second.grab_key_focus();
        await sleep(100);
        this._key(Clutter.KEY_Delete);
        await until('the rule to go', () => rows().length === 5);
        check('undo is offered', indicator._undo.visible);
        await this._shot('undo');
        indicator._undo.activate();
        await until('the rule to come back', () => rows().length === 6);
        const order = [...indicator._rules._list._getMenuItems()].map(item => item.label.text);
        check('it is back in its place', order[1] === '*.example.com');
        check('undo is gone', !indicator._undo.visible);

        // Nothing else moves when a list opens or closes.
        await sleep(400);
        const above = [...indicator._vpns.values()].flatMap(({power, traffic}) => [power, traffic.label]).concat(...rows(), ...rows().map(row => row.label), indicator._adder._entry,
            indicator._tailscaleSwitch, indicator._profiles.label);
        await this._still('a list opens', above, () => indicator._profiles.setSubmenuShown(true));
        // News while it is open must not close it.
        const option = indicator._profiles.menu._getMenuItems()[0];
        client.emit('changed');
        check('an open list stays as it is', indicator._profiles.menu.isOpen && option === indicator._profiles.menu._getMenuItems()[0]);
        await this._still('a list closes', above, () => indicator._profiles.setSubmenuShown(false));

        // Turning the VPN off and on.
        const {power: vpn, traffic} = [...indicator._vpns.values()][0];
        const fixed = [...rows(), indicator._adder._entry, indicator._tailscaleSwitch, indicator._profiles, indicator.menu.actor];
        await this._still('the VPN goes off', fixed, () => this._straight('it is turned off', vpn, () => vpn.activate()));
        await until('the VPN to go off', () => client.status.vpns.find(v => v.managed).health === 'off');
        check('the menu stays open', indicator.menu.isOpen);
        check('rules say they go directly', rows()[0]._state.text.startsWith(indicator._t.gettext('Direct')));
        await this._shot('vpn-off');
        await this._still('the VPN comes back', fixed, () => this._straight('it is turned on', vpn, () => vpn.activate()));
        await until('the VPN to come back', () => client.status.vpns.find(v => v.managed).health === 'healthy');

        await this._glides('the list of traffic', traffic, rows()[0]);
        await this._glides('the list of profiles', indicator._profiles, indicator.menu._getMenuItems().at(-1));

        // All traffic, and back.
        traffic.setSubmenuShown(true);
        await this._shot('traffic');
        traffic.menu._getMenuItems()[1].activate(Clutter.get_current_event());
        await until('all traffic', () => client.status.vpns.some(v => v.carries_all));
        check('the icon says so', indicator._icon.gicon === indicator._icons.everything);
        await this._shot('everything');
        traffic.menu._getMenuItems()[0].activate(Clutter.get_current_event());
        await until('only the chosen ones', () => !client.status.vpns.some(v => v.carries_all));

        // Changing the Tailscale profile asks first.
        indicator._profiles.setSubmenuShown(true);
        await this._shot('profiles');
        const home = indicator._profiles.menu._getMenuItems().find(item => item.label.text === 'HOME');
        home.activate(Clutter.get_current_event());
        await until('the question', () => indicator._dialog);
        await this._shot('question');
        const active = () => client.status.tailscale.profiles.find(p => p.active).label;
        this._key(Clutter.KEY_Escape);
        await until('the question to close', () => !indicator._dialog);
        check('cancelling changes nothing', active() === 'WORK');
        indicator._switchProfile(client.status.tailscale.profiles.find(p => p.label === 'HOME').id);
        await until('the question again', () => indicator._dialog);
        await sleep(400);
        this._key(Clutter.KEY_Return);
        await until('the new profile', () => active() === 'HOME');

        // A destination of the other Tailscale account.
        const notifier = Main.extensionManager.lookup(UUID).stateObj._notifier;
        indicator.menu.open();
        const chooser = indicator._adder._chooser;
        chooser.setSubmenuShown(true);
        await this._shot('ways');
        chooser.menu._getMenuItems().find(item => item.label.text.includes('WORK')).activate(Clutter.get_current_event());
        indicator._adder._entry.text = 'app.example.org';
        indicator._adder._add();
        await until('the new destination', () => client.status.rules.at(-1).target === 'app.example.org');
        check('it waits for its account', client.status.rules.at(-1).state === 'standby');
        await this._shot('standby');
        indicator.menu.close();
        GLib.file_set_contents(`${this._out}/open`, '');
        await until('the notice about Tailscale', () => notifier._shown.get('WORK')?.actions.length === 1);
        await this._shot('needed');
        notifier._shown.get('WORK').actions[0].activate();
        await until('its account', () => active() === 'WORK');
        GLib.file_set_contents(`${this._out}/open`, '');
        await until('it to go through Tailscale', () => client.status.rules.at(-1).state === 'via-tailscale');
        indicator.menu.open();
        await sleep(300);
        indicator._rules._scroll.vadjustment.value = 1000;
        await this._shot('via-tailscale');

        // A drop is announced, and so is the recovery.
        const notice = text => indicator._t.gettext(text).replace('%s', 'OFFICE');
        GLib.file_set_contents(`${this._out}/drop`, '');
        await until('the notice', () => notifier._shown.get('OFFICE')?.title === notice('%s is down'));
        check('the icon changes', client.status.vpns.some(v => v.managed && v.health !== 'healthy'));
        await this._shot('notice');
        await until('the second notice', () => notifier._shown.get('OFFICE')?.title === notice('%s is back'));
        check('one notice at a time', notifier._source.notifications.length === 1);

        // Leaving with a question in the air must not touch what is gone.
        const pending = indicator._try(() => client.history());
        Main.extensionManager.disableExtension(UUID);
        check('the answer is dropped in silence', await pending === false);
        Main.extensionManager.enableExtension(UUID);
        await until('it to return', () => this._indicator);
        indicator = this._indicator;
        client = indicator._client;
        await until('the state again', () => client.status);

        // Without a daemon.
        GLib.file_set_contents(`${this._out}/stop`, '');
        await until('the daemon to go', () => !client.status);
        indicator.menu.open();
        check('a way to start it', indicator._stopped.actor.visible && !indicator._running.actor.visible);
        await this._shot('stopped');
        indicator.menu.close();

        // Nothing is left behind, however many times it is turned on and off.
        for (let i = 0; i < 5; i++) {
            Main.extensionManager.disableExtension(UUID);
            await until('it to leave', () => !this._indicator);
            Main.extensionManager.enableExtension(UUID);
            await until('it to return', () => this._indicator);
        }
        check('it is active', Main.extensionManager.lookup(UUID).state === ExtensionState.ACTIVE);
        // Ending while something waits to be drawn upsets the shell itself.
        await sleep(500);
    }

    async _prefs() {
        Main.overview.hide();
        await until('the button', () => this._indicator);
        // The real window, as GNOME opens it.
        this._indicator.menu._getMenuItems().at(-1).activate(Clutter.get_current_event());
        const titles = () => global.get_window_actors().map(actor => actor.meta_window.title);
        await until('the window of the preferences', () => titles().includes('Splitway'));
        await sleep(1500);
        await this._shot('prefs-window');

        // And its pages one by one, in every look.
        for (const [look, contrast] of [['dark', '0'], ['contrast', '1'], ['light', '0']]) {
            const launcher = new Gio.SubprocessLauncher({flags: Gio.SubprocessFlags.STDERR_MERGE | Gio.SubprocessFlags.STDOUT_PIPE});
            launcher.setenv('SPLITWAY_TEST_LOOK', look, true);
            launcher.setenv('ADW_DEBUG_HIGH_CONTRAST', contrast, true);
            launcher.setenv('WAYLAND_DISPLAY', GLib.getenv('WAYLAND_DISPLAY') ?? 'wayland-0', true);
            const script = `${GLib.getenv('SPLITWAY_TEST_PREFS')}`;
            const process = launcher.spawnv(['gjs', '-m', script, this._out, GLib.getenv('SPLITWAY_TEST_PROGRAM')]);
            const [output] = await process.communicate_utf8_async(null, null);
            console.log(output);
            const wrong = output.split('\n').filter(line => /FAILED|CRITICAL|WARNING \*\*|JS ERROR/.test(line));
            if (!process.get_successful() || wrong.length > 0)
                throw new Error(`the preferences failed in ${look}: ${wrong.join('\n') || output}`);
        }
    }

    async _fresh() {
        await this._open();
        const indicator = this._indicator;
        const client = indicator._client;
        await until('the state', () => client.status);
        const offers = indicator._offers._getMenuItems();
        check('an offer for each VPN', offers.length === 2);
        check('only Tailscale to add through', indicator._adder._ways.every(way => way.kind === 'tailscale'));
        await this._shot('fresh');
        offers[1].activate(Clutter.get_current_event());
        await until('the question', () => indicator._dialog);
        await this._shot('fresh-question');
        this._key(Clutter.KEY_Return);
        await until('the VPN to be managed', () => client.status.vpns.some(v => v.managed));
        await until('the VPN to connect', () => client.status.vpns.find(v => v.managed).health === 'healthy');
        indicator.menu.open();
        await this._shot('fresh-managed');
        check('the offers are gone', indicator._offers._getMenuItems().length === 0);
    }
}
