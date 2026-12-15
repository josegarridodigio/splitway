// The list of rules inside the menu.

import Clutter from 'gi://Clutter';
import GObject from 'gi://GObject';
import Meta from 'gi://Meta';
import St from 'gi://St';

import {ensureActorVisibleInScrollView} from 'resource:///org/gnome/shell/misc/animationUtils.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

import {restText, ruleLine, ruleState, targetText} from './format.js';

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

        // Always two lines, so that a change of state moves nothing else.
        const texts = new St.BoxLayout({
            orientation: Clutter.Orientation.VERTICAL,
            x_expand: true,
            y_align: Clutter.ActorAlign.CENTER,
        });
        this.label = new St.Label();
        this._state = new St.Label({style_class: 'splitway-state', opacity: DIM});
        texts.add_child(this.label);
        texts.add_child(this._state);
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
        const line = ruleLine(rule, vpns, this._t);
        this.label.text = target;
        this._state.text = line;
        this._icon.icon_name = ruleState(rule, vpns, this._t).icon;
        this._remove.accessible_name = _('Remove %s').replace('%s', () => target);
        this.accessible_name = `${target}, ${line}`;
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
        this._wanted = null;
        this._laterId = 0;
        this.section = new PopupMenu.PopupMenuSection();
        this._list = new PopupMenu.PopupMenuSection();
        this._scroll = new St.ScrollView({
            style_class: 'splitway-rules vfade',
            hscrollbar_policy: St.PolicyType.NEVER,
            overlay_scrollbars: true,
            child: this._list.actor,
        });
        this.section.actor.add_child(this._scroll);
        this._empty = new PopupMenu.PopupMenuItem('', {reactive: false});
        this.section.addMenuItem(this._empty);
    }

    destroy() {
        if (this._laterId)
            global.compositor.get_laters().remove(this._laterId);
        this._list.destroy();
        this.section.destroy();
    }

    update(status) {
        const {rules, vpns} = status;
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
        this._empty.label.text = restText(status, this._t);
        this._showWanted();
    }

    /** Scrolls to a rule, also if its row is still on its way. */
    reveal(id) {
        this._wanted = id;
        this._showWanted();
    }

    _showWanted() {
        if (!this._items.has(this._wanted) || this._laterId)
            return;
        // A new row has no place until the list is laid out again.
        this._laterId = global.compositor.get_laters().add(Meta.LaterType.IDLE, () => {
            this._laterId = 0;
            const item = this._items.get(this._wanted);
            this._wanted = null;
            if (item?.mapped)
                ensureActorVisibleInScrollView(this._scroll, item);
            return false;
        });
    }
}
