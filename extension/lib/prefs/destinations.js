// The page with the destinations that use a VPN or Tailscale.

import Adw from 'gi://Adw';
import GObject from 'gi://GObject';
import Gtk from 'gi://Gtk';

import {ruleLine, ruleState, targetText, warningText, waysOut} from '../format.js';
import {DaemonPage, Follower, Rows, boxedList} from './common.js';

export const DestinationsPage = GObject.registerClass(
class DestinationsPage extends DaemonPage {
    constructor(context) {
        const {gettext: _} = context.t;
        super(context, {name: 'destinations', title: _('Destinations'), icon_name: 'view-list-symbolic'});
        this._status = null;
        this._ways = [];

        this._adder = new Adw.PreferencesGroup({
            title: _('Add a destination'),
            description: _('A domain, a wildcard such as *.example.com, an address or a range. You can paste a link.'),
        });
        this.entry = new Adw.EntryRow({title: _('Domain or address'), show_apply_button: true});
        this.entry.connect('apply', () => this._add());
        this._way = new Adw.ComboRow({title: _('Through')});
        this._adder.add(this.entry);
        this._adder.add(this._way);
        this.addGroup(this._adder);

        this._group = new Adw.PreferencesGroup({title: _('Chosen destinations')});
        const list = boxedList();
        this.rows = new Rows(list, rule => this._createRow(rule));
        this._group.add(list);
        this.addGroup(this._group);
    }

    update(status) {
        const {gettext: _} = this.context.t;
        const {rules} = status;
        this._status = status;
        const ways = waysOut(status);
        if (JSON.stringify(ways) !== JSON.stringify(this._ways)) {
            const chosen = this._ways[this._way.selected]?.key;
            this._ways = ways;
            this._way.model = Gtk.StringList.new(ways.map(way => way.label));
            this._way.selected = Math.max(0, ways.findIndex(way => way.key === chosen));
        }
        this._way.visible = ways.length > 1 || ways[0]?.kind === 'tailscale';
        this._adder.sensitive = ways.length > 0;
        this.rows.update(rules);
        this._group.description = rules.length > 0
            ? _('Everything else goes out directly. The first of two equal destinations wins.')
            : _('Everything goes out directly.');
    }

    async _add() {
        const text = this.entry.text.trim();
        const way = this._ways[this._way.selected];
        if (!text || !way)
            return;
        let warnings = [];
        const added = await this.context.attempt(async () => {
            ({warnings} = await this.context.client.addRule(text, way));
        });
        if (!added)
            return;
        this._clear();
        if (warnings.length > 0)
            this.context.toast(warningText(way, this.context.t));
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
            const {icon: name} = ruleState(rule, this._status, t);
            row.title = targetText(rule);
            row.subtitle = ruleLine(rule, this._status, t);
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
