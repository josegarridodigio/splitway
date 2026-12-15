// The daemon, as seen from the extension and its preferences.

import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';

Gio._promisify(Gio.DBusConnection.prototype, 'call');

const NAME = 'io.github.josegarridodigio.Splitway1';
const OBJECT = '/io/github/josegarridodigio/Splitway1';
const UNIT = 'splitway.service';
// Changing a Tailscale profile is the slowest thing the daemon does.
const TIMEOUT_MS = 40000;

/**
 * A problem the daemon explained. `code` is its stable name, or `Cancelled` when
 * the client went away meanwhile and whoever asked has gone with it.
 */
export class SplitwayError extends Error {
    constructor(code, message) {
        super(message);
        this.code = code;
    }

    static from(error) {
        if (error instanceof GLib.Error && error.matches(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED))
            return new SplitwayError('Cancelled', error.message);
        const remote = error instanceof GLib.Error ? Gio.DBusError.get_remote_error(error) : null;
        const prefix = `${NAME}.Error.`;
        if (remote?.startsWith(prefix)) {
            Gio.DBusError.strip_remote_error(error);
            return new SplitwayError(remote.slice(prefix.length), error.message);
        }
        const absent = ['ServiceUnknown', 'NameHasNoOwner', 'NoReply', 'UnknownObject'];
        const missing = absent.some(name => remote === `org.freedesktop.DBus.Error.${name}`);
        return new SplitwayError(missing ? 'NotRunning' : 'Internal', error.message);
    }
}

/** Follows the daemon. `status` is null while it is not running. */
export const SplitwayClient = GObject.registerClass({
    Signals: {
        'changed': {},
        'notice': {param_types: [GObject.TYPE_JSOBJECT]},
    },
}, class SplitwayClient extends GObject.Object {
    constructor(origin) {
        super();
        this.status = null;
        this._origin = origin;
        this._cancellable = new Gio.Cancellable();
        this._bus = Gio.DBus.session;
        const subscribe = (member, callback) => this._bus.signal_subscribe(
            NAME, NAME, member, OBJECT, null, Gio.DBusSignalFlags.NONE,
            (_bus, _sender, _path, _iface, _member, parameters) => callback(...parameters.deepUnpack()));
        this._subscriptions = [
            subscribe('StateChanged', state => this._update(JSON.parse(state))),
            subscribe('Notice', notice => this.emit('notice', JSON.parse(notice))),
        ];
        this._watch = Gio.bus_watch_name_on_connection(
            this._bus, NAME, Gio.BusNameWatcherFlags.NONE,
            () => this._refresh(),
            () => this._update(null));
    }

    destroy() {
        this._cancellable.cancel();
        this._subscriptions.forEach(id => this._bus.signal_unsubscribe(id));
        Gio.bus_unwatch_name(this._watch);
    }

    _update(status) {
        this.status = status;
        this.emit('changed');
    }

    async _refresh() {
        try {
            this._update(await this._call('GetState'));
        } catch (error) {
            // It may have left again already, and then the watch says so.
            if (error.code !== 'Cancelled' && error.code !== 'NotRunning')
                console.warn(`Splitway: ${error.message}`);
        }
    }

    async _call(method, parameters = null) {
        let reply;
        try {
            reply = await this._bus.call(
                NAME, OBJECT, NAME, method, parameters, new GLib.VariantType('(s)'),
                Gio.DBusCallFlags.NO_AUTO_START, TIMEOUT_MS, this._cancellable);
        } catch (error) {
            throw SplitwayError.from(error);
        }
        return JSON.parse(reply.deepUnpack()[0]);
    }

    _change(method, signature, values, confirmed) {
        const options = {
            'origin': new GLib.Variant('s', this._origin),
            'confirmed': new GLib.Variant('b', confirmed),
        };
        const parameters = new GLib.Variant(`(${signature}a{sv})`, [...values, options]);
        return this._call(method, parameters);
    }

    history() {
        return this._call('GetHistory');
    }

    clearHistory() {
        return this._call('ClearHistory');
    }

    /** `way` is one of those `waysOut` gives. */
    addRule(target, way) {
        const method = way.kind === 'tailscale' ? 'AddTailscaleRule' : 'AddRule';
        return this._change(method, 'ss', [target, way.id], false);
    }

    removeRule(id) {
        return this._change('RemoveRule', 't', [id], false);
    }

    undoRemove() {
        return this._change('UndoRemove', '', [], false);
    }

    setRuleEnabled(id, enabled) {
        return this._change('SetRuleEnabled', 'tb', [id, enabled], false);
    }

    setNotifications(on) {
        return this._change('SetNotifications', 'b', [on], false);
    }

    setTailscaleOnDemand(on) {
        return this._change('SetTailscaleOnDemand', 'b', [on], false);
    }

    // The callers of these have already told the user what will happen.

    setVpnOn(id, on) {
        return this._change('SetVpnOn', 'sb', [id, on], true);
    }

    setVpnConfig(id, {managed, connect_at_login, reconnect}) {
        return this._change('SetVpnConfig', 'sbbb', [id, managed, connect_at_login, reconnect], true);
    }

    setVpnAllTraffic(id, all) {
        return this._change('SetVpnAllTraffic', 'sb', [id, all], true);
    }

    setTailscaleOn(on) {
        return this._change('SetTailscaleOn', 'b', [on], true);
    }

    switchTailscale(id) {
        return this._change('SwitchTailscale', 's', [id], true);
    }

    /** Turns Tailscale on with a profile, even if another one is in use. */
    connectTailscale(id) {
        return this._change('ConnectTailscale', 's', [id], true);
    }

    async _systemd(method, parameters) {
        const manager = 'org.freedesktop.systemd1';
        try {
            return await this._bus.call(
                manager, '/org/freedesktop/systemd1', `${manager}.Manager`, method, parameters,
                null, Gio.DBusCallFlags.NONE, -1, this._cancellable);
        } catch (error) {
            const known = SplitwayError.from(error);
            if (known.code === 'Cancelled')
                throw known;
            Gio.DBusError.strip_remote_error(error);
            throw new SplitwayError('Service', error.message);
        }
    }

    /** Asks systemd to start the daemon. */
    async startDaemon() {
        await this._systemd('StartUnit', new GLib.Variant('(ss)', [UNIT, 'replace']));
    }

    /** Whether the daemon starts with the session, or null if it is not installed. */
    async startsWithSession() {
        try {
            const reply = await this._systemd('GetUnitFileState', new GLib.Variant('(s)', [UNIT]));
            return reply.deepUnpack()[0] === 'enabled';
        } catch {
            return null;
        }
    }

    async setStartsWithSession(on) {
        const change = on
            ? ['EnableUnitFiles', new GLib.Variant('(asbb)', [[UNIT], false, false])]
            : ['DisableUnitFiles', new GLib.Variant('(asb)', [[UNIT], false])];
        await this._systemd(...change);
        await this._systemd('Reload', null);
    }
});
