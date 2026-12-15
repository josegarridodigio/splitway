// The list of rules inside the menu.

import Clutter from 'gi://Clutter';
import GObject from 'gi://GObject';
import Pango from 'gi://Pango';
import St from 'gi://St';

import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

import {ruleState, ruleSummary, targetText} from './format.js';

/** Secondary text: lighter, but with enough contrast to read. */
export const DIM = 190;

/** One rule: what it is, where it goes and a button to remove it. */
const RuleItem = GObject.registerClass({
    Signals: {'remove': {}},
}, class RuleItem extends PopupMenu.PopupBaseMenuItem {
    _init(t) {
        super._init({activate: false, style_class: 'splitway-rule'});
        this._t = t;
        this._icon = new St.Icon({style_class: 'popup-menu-icon'});
        this.add_child(this._icon);

        const texts = new St.BoxLayout({
            orientation: Clutter.Orientation.VERTICAL,
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        });
        const line = new St.BoxLayout({style_class: 'splitway-rule-line'});
        this.label = new St.Label({x_expand: true});
        this._addresses = new St.Label({opacity: DIM});
        this._state = new St.Label({style_class: 'splitway-state'});
        line.add_child(this.label);
        line.add_child(this._addresses);
        line.add_child(this._state);
        this._explanation = new St.Label({style_class: 'splitway-explanation', opacity: DIM});
        this._explanation.clutter_text.set({line_wrap: true, ellipsize: Pango.EllipsizeMode.NONE});
        texts.add_child(line);
        texts.add_child(this._explanation);
        this.add_child(texts);

        this._remove = new St.Button({
            style_class: 'icon-button flat splitway-remove',
            icon_name: 'edit-delete-symbolic',
            can_focus: true,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this._remove.connect('clicked', () => this.emit('remove'));
        this.add_child(this._remove);
    }

    update(rule, vpns) {
        const {gettext: _} = this._t;
        const target = targetText(rule);
        const {label, icon, explanation} = ruleState(rule, vpns, this._t);
        const addresses = ruleSummary(rule, this._t);
        this.label.text = target;
        this._addresses.text = addresses;
        this._addresses.visible = addresses !== '';
        this._state.text = label;
        this._icon.icon_name = icon;
        this._explanation.text = explanation ?? '';
        this._explanation.visible = !!explanation;
        this._remove.accessible_name = _('Remove %s').replace('%s', () => target);
        // Everything the row shows, in one sentence.
        this.accessible_name = [target, addresses, label, explanation].filter(Boolean).join(', ');
    }

    vfunc_key_press_event(event) {
        if (event.get_key_symbol() === Clutter.KEY_Delete) {
            this.emit('remove');
            return Clutter.EVENT_STOP;
        }
        return super.vfunc_key_press_event(event);
    }
});

/** The rules, scrolling when there are many. */
export class RuleList {
    constructor(t, onRemove) {
        this._t = t;
        this._onRemove = onRemove;
        this._items = new Map();
        this.section = new PopupMenu.PopupMenuSection();
        this._list = new PopupMenu.PopupMenuSection();
        this._scroll = new St.ScrollView({
            style_class: 'splitway-rules vfade',
            hscrollbar_policy: St.PolicyType.NEVER,
            overlay_scrollbars: true,
            child: this._list.actor,
        });
        this.section.actor.add_child(this._scroll);
        const {gettext: _} = t;
        this._empty = new PopupMenu.PopupMenuItem(_('Everything goes out directly'), {reactive: false});
        this.section.addMenuItem(this._empty);
    }

    destroy() {
        this._list.destroy();
        this.section.destroy();
    }

    update({rules, vpns}) {
        const current = new Set(rules.map(rule => rule.id));
        for (const [id, item] of this._items) {
            if (!current.has(id)) {
                item.destroy();
                this._items.delete(id);
            }
        }
        // Rows are kept, so that the keyboard focus stays where it was.
        rules.forEach((rule, position) => {
            let item = this._items.get(rule.id);
            if (!item) {
                item = new RuleItem(this._t);
                item.connect('remove', () => this._onRemove(rule.id));
                this._items.set(rule.id, item);
                this._list.addMenuItem(item, position);
            }
            item.update(rule, vpns);
        });
        this._scroll.visible = rules.length > 0;
        this._empty.visible = rules.length === 0;
    }
}
