// A line of the menu that says what went wrong.

import GObject from 'gi://GObject';
import Pango from 'gi://Pango';
import St from 'gi://St';

import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

export const Problem = GObject.registerClass(
class Problem extends PopupMenu.PopupBaseMenuItem {
    _init() {
        // Not a choice, but not greyed out either: it has to be read.
        super._init({activate: false, hover: false, can_focus: false});
        this.add_child(new St.Icon({style_class: 'popup-menu-icon', icon_name: 'dialog-warning-symbolic'}));
        this.label = new St.Label({x_expand: true});
        this.label.clutter_text.set({line_wrap: true, ellipsize: Pango.EllipsizeMode.NONE});
        this.add_child(this.label);
        this.label_actor = this.label;
        this.visible = false;
    }

    /** Shows a text, or nothing with null. */
    say(text) {
        this.label.text = text ?? '';
        this.visible = text !== null;
    }
});
