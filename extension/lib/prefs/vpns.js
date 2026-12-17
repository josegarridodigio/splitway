// The page where the user chooses which VPNs Splitway manages.

import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Gtk from 'gi://Gtk';

import {trafficOptions, vpnState} from '../format.js';
import {DaemonPage, Follower} from './common.js';

class VpnGroup {
    constructor(context, vpn) {
        this._context = context;
        this._vpn = vpn;
        const {gettext: _} = context.t;
        this.group = new Adw.PreferencesGroup();

        this.managed = new Follower(
            new Adw.SwitchRow({title: _('Manage with Splitway')}),
            on => this._manage(on));
        this._options = trafficOptions(context.t);
        this._traffic = new Adw.ComboRow({
            title: _('Traffic'),
            subtitle: _('Turning the VPN on from the system menu means all traffic'),
            model: Gtk.StringList.new(this._options.map(option => option.label)),
        });
        this._followingTraffic = false;
        this._traffic.connect('notify::selected', () => this._chooseTraffic());
        this._login = new Follower(
            new Adw.SwitchRow({title: _('Connect at login')}),
            on => this._set({connect_at_login: on}));
        this._reconnect = new Follower(
            new Adw.SwitchRow({title: _('Reconnect when it drops')}),
            on => this._set({reconnect: on}));
        this._pushed = new Adw.ActionRow({
            title: _('Also routed by this VPN'),
            subtitle_selectable: true,
        });
        for (const row of [this.managed.row, this._traffic, this._login.row, this._reconnect.row, this._pushed])
            this.group.add(row);
        this.update(vpn);
    }

    update(vpn) {
        this._vpn = vpn;
        const {gettext: _} = this._context.t;
        this.group.title = GLib.markup_escape_text(vpn.name, -1);
        this.group.description = vpnState(vpn, this._context.t).label;
        this.managed.follow(vpn.managed);
        this.managed.row.subtitle = vpn.supported
            ? _('Otherwise Splitway leaves this VPN alone')
            : _('Splitway cannot choose the routes of a VPN over PPP, such as L2TP');
        // One that is managed all the same can still be let go.
        this.managed.row.sensitive = vpn.supported || vpn.managed;
        this._login.follow(vpn.connect_at_login);
        this._reconnect.follow(vpn.reconnect);
        this._followingTraffic = true;
        this._traffic.selected = this._options.findIndex(option => option.id === vpn.traffic);
        this._followingTraffic = false;
        this._traffic.sensitive = vpn.managed;
        this._login.row.sensitive = vpn.managed;
        this._reconnect.row.sensitive = vpn.managed;
        this._pushed.visible = vpn.managed && vpn.pushed.length > 0;
        this._pushed.subtitle = vpn.pushed.join(', ');
    }

    async _chooseTraffic() {
        if (this._followingTraffic)
            return;
        const {id} = this._options[this._traffic.selected];
        if (!await this._context.attempt(() => this._context.client.setVpnAllTraffic(this._vpn.id, id === 'all')))
            this.update(this._vpn);
    }

    async _set(changes) {
        const {managed, connect_at_login, reconnect} = this._vpn;
        const settings = {managed, connect_at_login, reconnect, ...changes};
        const done = await this._context.attempt(
            () => this._context.client.setVpnConfig(this._vpn.id, settings));
        if (!done)
            this.update(this._vpn);
        return done;
    }

    async _manage(on) {
        const {gettext: _} = this._context.t;
        const {client} = this._context;
        const name = text => text.replace('%s', () => this._vpn.name);
        const agreed = on
            ? await this._context.confirm(
                name(_('Use %s only for chosen sites?')),
                _('Splitway will stop this VPN from carrying all traffic and reconnect it. You can undo this in Settings.'),
                _('Continue'))
            : await this._context.confirm(
                name(_('Stop managing %s?')),
                _('It gets its original settings back. If it carried all traffic before, it will again. It reconnects now.'),
                _('Stop managing'));
        if (!agreed) {
            this.update(this._vpn);
            return;
        }
        if (!on)
            await this._set({managed: false});
        else if (await this._set({managed: true, connect_at_login: true, reconnect: true}))
            await this._context.attempt(() => client.setVpnOn(this._vpn.id, true));
    }
}

export const VpnsPage = GObject.registerClass(
class VpnsPage extends DaemonPage {
    constructor(context) {
        const {gettext: _} = context.t;
        super(context, {name: 'vpns', title: _('VPNs'), icon_name: 'network-vpn-symbolic'});
        this.groups = new Map();

        // Profiles and passwords belong to the system's settings.
        this._system = new Adw.PreferencesGroup();
        const row = new Adw.ButtonRow({
            title: _('Add or edit VPNs in GNOME Settings'),
            end_icon_name: 'adw-external-link-symbolic',
        });
        row.connect('activated', () => context.attempt(() => {
            Gio.Subprocess.new(['gnome-control-center', 'network'], Gio.SubprocessFlags.NONE);
        }));
        this._system.add(row);
        this.addGroup(this._system);
    }

    update({vpns}) {
        for (const [id, entry] of this.groups) {
            if (!vpns.some(vpn => vpn.id === id)) {
                this.removeGroup(entry.group);
                this.groups.delete(id);
            }
        }
        for (const vpn of vpns) {
            const entry = this.groups.get(vpn.id);
            if (entry) {
                entry.update(vpn);
                continue;
            }
            const created = new VpnGroup(this.context, vpn);
            this.groups.set(vpn.id, created);
            // The way to the system's settings stays last.
            this.removeGroup(this._system);
            this.addGroup(created.group);
            this.addGroup(this._system);
        }
    }
});
