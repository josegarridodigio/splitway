// The row to add a destination.

import Clutter from 'gi://Clutter';
import St from 'gi://St';

import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

import {Choices} from './choices.js';
import {errorText, warningText, waysOut} from './format.js';
import {Problem} from './problem.js';

export class Adder {
    constructor(client, t) {
        this._client = client;
        this._t = t;
        this._way = null;
        this._ways = [];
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

        this._chooser = new Choices();
        this._chooser.connect('chosen', (_item, id) => {
            this._way = this._ways.find(way => way.key === id);
            this.update(this._client.status);
        });
        this.section.addMenuItem(this._chooser);
    }

    destroy() {
        this.section.destroy();
    }

    update(status) {
        const {gettext: _} = this._t;
        this._ways = waysOut(status);
        this.section.actor.visible = this._ways.length > 0;
        const way = this._ways.find(({key}) => key === this._way?.key) ?? this._ways[0] ?? null;
        this._way = way;
        if (!way)
            return;
        // With a single VPN there is nothing to choose nor to explain.
        this._chooser.visible = this._ways.length > 1 || way.kind === 'tailscale';
        this._chooser.label.text = _('Add through %s').replace('%s', () => way.label);
        this._chooser.update(this._ways.map(({key, label}) => ({id: key, label})), way.key);
    }

    async _add() {
        const text = this._entry.text.trim();
        if (!text || this._busy)
            return;
        this._busy = true;
        try {
            const way = this._way;
            const {warnings} = await this._client.addRule(text, way);
            this._entry.text = '';
            if (warnings.length > 0)
                this._problem.say(warningText(way, this._t));
        } catch (error) {
            if (error.code === 'Cancelled')
                return;
            this._problem.say(errorText(error, this._t));
        } finally {
            this._busy = false;
        }
    }
}
