// Generated with AI for personal use.
// Do NOT upload to extensions.gnome.org (EGO) unless you understand JavaScript
// and can maintain this code.

// Splitway: choose what goes through a VPN from the top bar.
//
// The daemon does the work. This only shows what it says and passes on what
// the user asks for.

import Gio from 'gi://Gio';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

import {SplitwayClient} from './lib/client.js';
import {Indicator} from './lib/menu.js';
import {Notifier} from './lib/notifier.js';

export default class SplitwayExtension extends Extension {
    enable() {
        const t = {
            gettext: text => this.gettext(text),
            ngettext: (one, many, n) => this.ngettext(one, many, n),
            pgettext: (context, text) => this.pgettext(context, text),
        };
        const icon = name => Gio.icon_new_for_string(`${this.path}/icons/splitway-${name}-symbolic.svg`);
        const icons = {
            connected: icon('connected'),
            everything: icon('everything'),
            degraded: icon('degraded'),
            disconnected: icon('disconnected'),
        };
        this._client = new SplitwayClient('menu');
        this._notifier = new Notifier(this._client, icons, t);
        this._indicator = new Indicator({
            client: this._client,
            icons,
            t,
            openPreferences: () => this.openPreferences(),
        });
        Main.panel.addToStatusArea(this.uuid, this._indicator);
    }

    disable() {
        this._indicator.destroy();
        this._notifier.destroy();
        this._client.destroy();
        this._indicator = null;
        this._notifier = null;
        this._client = null;
    }
}
