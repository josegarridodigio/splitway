// What every page of the preferences needs.

import Adw from 'gi://Adw';
import GObject from 'gi://GObject';
import Gtk from 'gi://Gtk';

import {errorText} from '../format.js';

/** The window's shared parts: the client, the translations and how to report. */
export class Context {
    constructor(window, client, t) {
        this.window = window;
        this.client = client;
        this.t = t;
        this._toast = null;
    }

    /** Says something in passing. The newest matters most, so it does not wait. */
    toast(title, {label = null, onClick = null} = {}) {
        this._toast?.dismiss();
        const toast = new Adw.Toast({title, use_markup: false, button_label: label});
        if (onClick)
            toast.connect('button-clicked', onClick);
        toast.connect('dismissed', () => {
            if (this._toast === toast)
                this._toast = null;
        });
        this._toast = toast;
        this.window.add_toast(toast);
    }

    /** Does something and says what went wrong. Returns whether it worked. */
    async attempt(action) {
        // What went wrong before no longer matters.
        this._toast?.dismiss();
        try {
            await action();
            return true;
        } catch (error) {
            if (error.code === 'Cancelled')
                return false;
            this.toast(errorText(error, this.t));
            return false;
        }
    }

    /** Asks before something that can cut the connection. */
    confirm(heading, body, accept) {
        const {gettext: _} = this.t;
        const dialog = new Adw.AlertDialog({heading, body, default_response: 'cancel', close_response: 'cancel'});
        dialog.add_response('cancel', _('Cancel'));
        dialog.add_response('accept', accept);
        dialog.set_response_appearance('accept', Adw.ResponseAppearance.SUGGESTED);
        return new Promise(resolve => {
            dialog.choose(this.window, null, (_dialog, result) => resolve(dialog.choose_finish(result) === 'accept'));
        });
    }
}

/** A switch that shows a state and asks for changes, without mixing both up. */
export class Follower {
    constructor(row, onChange) {
        this.row = row;
        this._following = false;
        row.connect('notify::active', () => {
            if (!this._following)
                onChange(row.active);
        });
    }

    follow(active) {
        this._following = true;
        this.row.active = active;
        this._following = false;
    }
}

/** Keeps one row for each item of a list, in order, reusing the rows there are. */
export class Rows {
    constructor(list, create) {
        this._list = list;
        this._create = create;
        this._rows = new Map();
    }

    update(items) {
        const current = new Set(items.map(item => item.id));
        for (const [id, entry] of this._rows) {
            if (!current.has(id)) {
                this._list.remove(entry.row);
                this._rows.delete(id);
            }
        }
        items.forEach((item, position) => {
            let entry = this._rows.get(item.id);
            if (!entry) {
                entry = this._create(item);
                this._rows.set(item.id, entry);
                this._list.insert(entry.row, position);
            }
            entry.update(item);
        });
        this._list.visible = items.length > 0;
    }

    get(id) {
        return this._rows.get(id);
    }
}

/** A page that depends on the daemon, and offers to start it when it is stopped. */
export const DaemonPage = GObject.registerClass(
class DaemonPage extends Adw.PreferencesPage {
    constructor(context, properties) {
        const {gettext: _} = context.t;
        super(properties);
        this.context = context;
        this._groups = new Set();
        const button = new Gtk.Button({
            label: _('Start it'),
            halign: Gtk.Align.CENTER,
            css_classes: ['pill', 'suggested-action'],
        });
        button.connect('clicked', () => context.attempt(() => context.client.startDaemon()));
        this.stopped = new Adw.PreferencesGroup();
        this.stopped.add(new Adw.StatusPage({
            icon_name: 'network-vpn-disconnected-symbolic',
            title: _('Splitway is not running'),
            description: _('Until it starts, your destinations may not use their VPN.'),
            child: button,
        }));
        this.add(this.stopped);
    }

    addGroup(group) {
        this._groups.add(group);
        this.add(group);
    }

    removeGroup(group) {
        this._groups.delete(group);
        this.remove(group);
    }

    /** Shows a state of the daemon, or that there is none. */
    follow(status) {
        this.stopped.visible = !status;
        this._groups.forEach(group => {
            group.visible = !!status;
        });
        if (status)
            this.update(status);
    }
});

/** A list with rounded corners to put rows in. */
export function boxedList() {
    return new Gtk.ListBox({selection_mode: Gtk.SelectionMode.NONE, css_classes: ['boxed-list']});
}
