// The row to add a destination.

import Clutter from 'gi://Clutter';
import St from 'gi://St';

import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

import {errorText} from './format.js';
import {Problem} from './problem.js';

export class Adder {
    constructor(client, t) {
        this._client = client;
        this._t = t;
        this._vpn = null;
        this._busy = false;
        const {gettext: _} = t;
        this.section = new PopupMenu.PopupMenuSection();

        const row = new PopupMenu.PopupBaseMenuItem({
            activate: false,
            hover: false,
            can_focus: false,
            style_class: 'splitway-adder',
        });
        this._entry = new St.Entry({
            hint_text: _('Add a domain or address'),
            accessible_name: _('Add a domain or address'),
            can_focus: true,
            x_expand: true,
        });
        this._entry.clutter_text.connect('activate', () => this._add());
        this._entry.clutter_text.connect('text-changed', () => this._problem.say(null));
        this._button = new St.Button({
            style_class: 'icon-button',
            icon_name: 'list-add-symbolic',
            accessible_name: _('Add'),
            can_focus: true,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._button.connect('clicked', () => this._add());
        row.add_child(this._entry);
        row.add_child(this._button);
        this.section.addMenuItem(row);

        this._problem = new Problem();
        this.section.addMenuItem(this._problem);

        this._chooser = new PopupMenu.PopupSubMenuMenuItem('');
        this.section.addMenuItem(this._chooser);
    }

    destroy() {
        this.section.destroy();
    }

    update({vpns}) {
        const {gettext: _} = this._t;
        const managed = vpns.filter(vpn => vpn.managed);
        this.section.actor.visible = managed.length > 0;
        if (!managed.some(vpn => vpn.id === this._vpn))
            this._vpn = managed[0]?.id ?? null;
        const chosen = managed.find(vpn => vpn.id === this._vpn);
        this._chooser.visible = managed.length > 1;
        if (!chosen)
            return;
        this._chooser.label.text = _('Add through %s').replace('%s', () => chosen.name);
        this._chooser.menu.removeAll();
        for (const vpn of managed) {
            const item = new PopupMenu.PopupMenuItem(vpn.name);
            item.setOrnament(vpn === chosen ? PopupMenu.Ornament.DOT : PopupMenu.Ornament.NO_DOT);
            item.activate = () => {
                this._vpn = vpn.id;
                this._chooser.setSubmenuShown(false);
                this.update({vpns});
            };
            this._chooser.menu.addMenuItem(item);
        }
    }

    async _add() {
        const text = this._entry.text.trim();
        if (!text || this._busy)
            return;
        this._busy = true;
        try {
            const {warnings} = await this._client.addRule(text, this._vpn);
            this._entry.text = '';
            const {gettext: _} = this._t;
            if (warnings.length > 0)
                this._problem.say(_('Added. It overlaps your local network, which keeps its own addresses'));
        } catch (error) {
            if (error.code === 'Cancelled')
                return;
            this._problem.say(errorText(error, this._t));
        } finally {
            this._busy = false;
        }
    }
}
