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
            subtitle: _('When a VPN drops and when it is back'),
        }), on => this._setNotifications(on));
        group.add(this.notifications.row);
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
