// The latest changes and who made them.

import Adw from 'gi://Adw';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import Gtk from 'gi://Gtk';

import {activityText, agoText} from '../format.js';
import {DaemonPage, boxedList} from './common.js';

export const ActivityPage = GObject.registerClass(
class ActivityPage extends DaemonPage {
    constructor(context) {
        const {gettext: _} = context.t;
        super(context, {name: 'activity', title: _('Activity'), icon_name: 'document-open-recent-symbolic'});
        const group = new Adw.PreferencesGroup({
            title: _('Latest changes'),
            description: _('What changed in Splitway, and who did it. Changes older than 30 days are deleted.'),
        });
        this.clear = new Gtk.Button({
            label: _('Clear'),
            valign: Gtk.Align.CENTER,
            css_classes: ['flat'],
        });
        this.clear.connect('clicked', () => this._clear());
        group.header_suffix = this.clear;
        this.list = boxedList();
        this._empty = new Adw.ActionRow({title: _('No changes yet')});
        this.list.append(this._empty);
        group.add(this.list);
        this.addGroup(group);
    }

    async _clear() {
        const {gettext: _} = this.context.t;
        const agreed = await this.context.confirm(
            _('Clear the activity?'),
            _('Only the list is deleted. Your destinations and settings stay as they are.'),
            _('Clear'));
        if (agreed && await this.context.attempt(() => this.context.client.clearHistory()))
            this.update();
    }

    async update() {
        let changes;
        try {
            ({changes} = await this.context.client.history());
        } catch {
            // The page goes away with the daemon.
            return;
        }
        const {t} = this.context;
        this.clear.sensitive = changes.length > 0;
        this.list.remove_all();
        const now = GLib.DateTime.new_now_utc().to_unix();
        for (const change of changes) {
            const {title, icon, origin} = activityText(change, t);
            const row = new Adw.ActionRow({
                title,
                subtitle: [origin, agoText(now - change.at, t)].join(' · '),
                use_markup: false,
            });
            row.add_prefix(new Gtk.Image({icon_name: icon}));
            this.list.append(row);
        }
        if (changes.length === 0)
            this.list.append(this._empty);
    }
});
