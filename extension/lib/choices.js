// A submenu to choose one of several things.

import GObject from 'gi://GObject';

import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

export const Choices = GObject.registerClass({
    Signals: {'chosen': {param_types: [GObject.TYPE_STRING]}},
}, class Choices extends PopupMenu.PopupSubMenuMenuItem {
    _init() {
        super._init('');
        this._shown = null;
    }

    /** Shows the options, each with an id and a label, with one of them marked. */
    update(options, current) {
        // Made again only when they change: otherwise an open list would close
        // and lose the keyboard focus with every piece of news.
        const wanted = JSON.stringify([options, current]);
        if (wanted === this._shown)
            return;
        this._shown = wanted;
        this.menu.removeAll();
        for (const {id, label} of options) {
            const item = new PopupMenu.PopupMenuItem(label);
            item.setOrnament(id === current ? PopupMenu.Ornament.DOT : PopupMenu.Ornament.NO_DOT);
            item.activate = () => {
                this.setSubmenuShown(false);
                if (id !== current)
                    this.emit('chosen', id);
            };
            this.menu.addMenuItem(item);
        }
    }
});
