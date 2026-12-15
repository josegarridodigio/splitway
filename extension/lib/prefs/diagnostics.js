// What `splitway doctor` finds, ready to copy.

import Adw from 'gi://Adw';
import Gio from 'gi://Gio';
import GObject from 'gi://GObject';
import Gtk from 'gi://Gtk';

import {boxedList} from './common.js';

Gio._promisify(Gio.Subprocess.prototype, 'communicate_utf8_async');

export const DiagnosticsPage = GObject.registerClass(
class DiagnosticsPage extends Adw.PreferencesPage {
    constructor(context, program) {
        const {gettext: _} = context.t;
        super({name: 'diagnostics', title: _('Diagnostics'), icon_name: 'dialog-information-symbolic'});
        this._context = context;
        this._program = program;
        this.report = null;

        const buttons = new Gtk.Box({spacing: 6, valign: Gtk.Align.CENTER});
        this._copy = new Gtk.Button({label: _('Copy'), sensitive: false});
        this._copy.connect('clicked', () => {
            this.get_clipboard().set(this.report);
            context.toast(_('Copied. It holds no personal data'));
        });
        const again = new Gtk.Button({icon_name: 'view-refresh-symbolic', tooltip_text: _('Check again')});
        again.connect('clicked', () => this._examine());
        buttons.append(this._copy);
        buttons.append(again);
        const group = new Adw.PreferencesGroup({
            title: _('Installation'),
            description: _('A report in English, ready to paste when asking for help.'),
            header_suffix: buttons,
        });
        this._list = boxedList();
        this._list.visible = false;
        group.add(this._list);
        this.add(group);
        this.connect('map', () => {
            if (!this.report)
                this._examine();
        });
    }

    async _examine() {
        const {gettext: _} = this._context.t;
        let report;
        try {
            const process = Gio.Subprocess.new(
                [this._program, '--json', 'doctor'], Gio.SubprocessFlags.STDOUT_PIPE);
            const [output] = await process.communicate_utf8_async(null, null);
            report = JSON.parse(output);
        } catch (error) {
            console.warn(`Splitway: ${error.message}`);
            this._context.toast(_('The splitway command could not be run'));
            return;
        }
        this._list.remove_all();
        for (const {name, ok, detail} of report.checks) {
            const row = new Adw.ActionRow({title: name, subtitle: detail, use_markup: false});
            const icon = new Gtk.Image({
                icon_name: ok ? 'object-select-symbolic' : 'dialog-warning-symbolic',
                css_classes: [ok ? 'success' : 'warning'],
            });
            icon.update_property([Gtk.AccessibleProperty.LABEL], [ok ? _('Correct') : _('Problem')]);
            row.add_prefix(icon);
            this._list.append(row);
        }
        this._list.visible = true;
        this.report = report.checks
            .map(({name, ok, detail}) => `${ok ? 'ok  ' : 'FAIL'} ${name}: ${detail}`)
            .join('\n');
        this._copy.sensitive = true;
    }
});
