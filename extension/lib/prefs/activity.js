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
            description: _('What changed in Splitway, and whether it was you, the command line or an AI agent.'),
        });
        this.list = boxedList();
        this._empty = new Adw.ActionRow({title: _('No changes yet')});
        this.list.append(this._empty);
        group.add(this.list);
        this.addGroup(group);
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
