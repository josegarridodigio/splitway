// Notifications about VPNs that drop and come back.

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as MessageTray from 'resource:///org/gnome/shell/ui/messageTray.js';

import {noticeText} from './format.js';

export class Notifier {
    constructor(client, icons, t) {
        this._icons = icons;
        this._t = t;
        this._client = client;
        this._source = null;
        // One per VPN, so that "it is back" replaces "it is down".
        this._shown = new Map();
        this._noticeId = client.connect('notice', (_client, kind, vpn) => this._show(kind, vpn));
    }

    destroy() {
        this._client.disconnect(this._noticeId);
        this._source?.destroy();
    }

    _show(kind, vpn) {
        const text = noticeText(kind, vpn, this._t);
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
            gicon: this._icons[{'vpn-back': 'connected', 'all-traffic': 'everything'}[kind] ?? 'degraded'],
        });
        notification.connect('destroy', () => {
            if (this._shown.get(vpn) === notification)
                this._shown.delete(vpn);
        });
        // In this order: a source without notifications goes away.
        const previous = this._shown.get(vpn);
        this._shown.set(vpn, notification);
        this._source.addNotification(notification);
        previous?.destroy();
    }
}
