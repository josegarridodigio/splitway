// The page with the destinations that use a VPN.

import Adw from 'gi://Adw';
import GObject from 'gi://GObject';
import Gtk from 'gi://Gtk';

import {ruleState, ruleSummary, targetText} from '../format.js';
import {DaemonPage, Follower, Rows, boxedList} from './common.js';

export const DestinationsPage = GObject.registerClass(
class DestinationsPage extends DaemonPage {
    constructor(context) {
        const {gettext: _} = context.t;
        super(context, {name: 'destinations', title: _('Destinations'), icon_name: 'view-list-symbolic'});
        this._vpns = [];
        this._managed = [];

        this._adder = new Adw.PreferencesGroup({
            title: _('Add a destination'),
            description: _('A domain, a wildcard such as *.example.com, an address or a range. You can paste a link.'),
        });
        this.entry = new Adw.EntryRow({title: _('Domain or address'), show_apply_button: true});
        this.entry.connect('apply', () => this._add());
        this._vpn = new Adw.ComboRow({title: _('Through')});
        this._adder.add(this.entry);
        this._adder.add(this._vpn);
        this.addGroup(this._adder);

        this._group = new Adw.PreferencesGroup({title: _('Destinations that use a VPN')});
        const list = boxedList();
        this.rows = new Rows(list, rule => this._createRow(rule));
        this._group.add(list);
        this.addGroup(this._group);
    }

    update({rules, vpns}) {
        const {gettext: _} = this.context.t;
        this._vpns = vpns;
        const managed = vpns.filter(vpn => vpn.managed);
        const names = list => list.map(vpn => `${vpn.id} ${vpn.name}`).join();
        if (names(managed) !== names(this._managed)) {
            this._managed = managed;
            this._vpn.model = Gtk.StringList.new(managed.map(vpn => vpn.name));
        }
        this._vpn.visible = managed.length > 1;
        this._adder.sensitive = managed.length > 0;
        this.rows.update(rules);
        this._group.description = rules.length > 0
            ? _('Everything else goes out directly. The first of two equal destinations wins.')
            : _('Everything goes out directly.');
    }

    async _add() {
        const text = this.entry.text.trim();
        const vpn = this._managed[this._vpn.selected];
        if (!text || !vpn)
            return;
        if (await this.context.attempt(() => this.context.client.addRule(text, vpn.id)))
            this._clear();
    }

    _clear() {
        // Otherwise the row offers to apply the text that has just gone.
        this.entry.show_apply_button = false;
        this.entry.text = '';
        this.entry.show_apply_button = true;
    }

    _createRow({id}) {
        const {client, t} = this.context;
        const {gettext: _} = t;
        const icon = new Gtk.Image();
        const row = new Adw.ActionRow({use_markup: false});
        row.add_prefix(icon);
        const enabled = new Gtk.Switch({valign: Gtk.Align.CENTER});
        const follower = new Follower(enabled, async on => {
            if (!await this.context.attempt(() => client.setRuleEnabled(id, on)))
                follower.follow(!on);
        });
        const remove = new Gtk.Button({
            icon_name: 'user-trash-symbolic',
            valign: Gtk.Align.CENTER,
            css_classes: ['flat'],
        });
        remove.connect('clicked', () => this._remove(id, row.title));
        row.add_suffix(enabled);
        row.add_suffix(remove);

        const update = rule => {
            const {label, icon: name, explanation} = ruleState(rule, this._vpns, t);
            row.title = targetText(rule);
            row.subtitle = [explanation ?? label, ruleSummary(rule, t)].filter(Boolean).join(' · ');
            icon.icon_name = name;
            follower.follow(rule.enabled);
            remove.tooltip_text = _('Remove %s').replace('%s', () => row.title);
            enabled.update_property([Gtk.AccessibleProperty.LABEL], [row.title]);
        };
        return {row, update, enabled, remove};
    }

    async _remove(id, target) {
        const {gettext: _} = this.context.t;
        const {client} = this.context;
        if (!await this.context.attempt(() => client.removeRule(id)))
            return;
        this.context.toast(_('%s removed').replace('%s', () => target), {
            label: _('Undo'),
            onClick: () => this.context.attempt(() => client.undoRemove()),
        });
    }
});
