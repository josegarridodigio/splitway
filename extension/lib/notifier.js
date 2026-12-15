// Notifications about VPNs that drop and come back, and Tailscale when it is needed.

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as MessageTray from 'resource:///org/gnome/shell/ui/messageTray.js';

import {errorText, noticeText} from './format.js';

export class Notifier {
    constructor(client, icons, t) {
        this._icons = icons;
        this._t = t;
        this._client = client;
        this._source = null;
        // One per VPN or Tailscale profile, so that "it is back" replaces "it is down".
        this._shown = new Map();
        this._noticeId = client.connect('notice', (_client, notice) => this._show(notice));
    }

    destroy() {
        this._client.disconnect(this._noticeId);
        this._source?.destroy();
    }

    _show(notice) {
        const {kind, name, profile} = notice;
        const text = noticeText(notice, this._t);
        if (!text)
            return;
        if (!this._source) {
            this._source = new MessageTray.Source({title: 'Splitway', icon: this._icons.connected});
            this._source.connect('destroy', () => {
                this._source = null;
                this._shown.clear();
            });
            Main.messageTray.add(this._source);
        }
        const notification = new MessageTray.Notification({
            source: this._source,
            title: text.title,
            body: text.body,
            gicon: this._icons[{'vpn-back': 'connected', 'tailscale-on': 'connected', 'all-traffic': 'everything'}[kind] ?? 'degraded'],
        });
        if (text.button)
            notification.addAction(text.button, () => this._connect(profile));
        notification.connect('destroy', () => {
            if (this._shown.get(name) === notification)
                this._shown.delete(name);
        });
        // In this order: a source without notifications goes away.
        const previous = this._shown.get(name);
        this._shown.set(name, notification);
        this._source.addNotification(notification);
        previous?.destroy();
    }

    async _connect(profile) {
        try {
            await this._client.connectTailscale(profile);
        } catch (error) {
            if (error.code !== 'Cancelled')
                Main.notifyError('Splitway', errorText(error, this._t));
        }
    }
}
