// Notifications and starting with the session.

import Adw from 'gi://Adw';
import GObject from 'gi://GObject';

import {DaemonPage, Follower} from './common.js';

export const GeneralPage = GObject.registerClass(
class GeneralPage extends DaemonPage {
    constructor(context) {
        const {gettext: _} = context.t;
        super(context, {name: 'general', title: _('General'), icon_name: 'preferences-system-symbolic'});

        const group = new Adw.PreferencesGroup();
        this.notifications = new Follower(new Adw.SwitchRow({
            title: _('Notifications'),
            subtitle: _('When a VPN drops, and when a destination needs Tailscale'),
        }), on => this._setNotifications(on));
        group.add(this.notifications.row);
        this._onDemand = new Follower(new Adw.SwitchRow({
            title: _('Turn on Tailscale when it is needed'),
            subtitle: _('On opening a destination that uses it, unless another account is in use'),
        }), on => this._setOnDemand(on));
        group.add(this._onDemand.row);
        this._autostart = new Follower(new Adw.SwitchRow({
            title: _('Start with the session'),
            subtitle: _('Without it, every destination goes out directly'),
        }), on => this._setAutostart(on));
        group.add(this._autostart.row);
        this.addGroup(group);
        this._readAutostart();
    }

    update(status) {
        this.notifications.follow(status.notifications);
        this._onDemand.follow(status.tailscale_on_demand);
        this._onDemand.row.visible = !!status.tailscale;
    }

    async _setOnDemand(on) {
        if (!await this.context.attempt(() => this.context.client.setTailscaleOnDemand(on)))
            this._onDemand.follow(!on);
    }

    async _setNotifications(on) {
        if (!await this.context.attempt(() => this.context.client.setNotifications(on)))
            this.notifications.follow(!on);
    }

    async _readAutostart() {
        const enabled = await this.context.client.startsWithSession();
        this._autostart.row.sensitive = enabled !== null;
        this._autostart.follow(enabled ?? false);
    }

    async _setAutostart(on) {
        if (!await this.context.attempt(() => this.context.client.setStartsWithSession(on)))
            this._autostart.follow(!on);
    }
});
