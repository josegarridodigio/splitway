// Uses the preferences as a person would. `scripts/test-extension.sh` runs it
// inside the isolated GNOME Shell: gjs -m tests/prefs.js <directory> <program>

import Adw from 'gi://Adw';
import GLib from 'gi://GLib';
import Gtk from 'gi://Gtk';
import Gettext from 'gettext';
import System from 'system';

import {fillWindow} from '../lib/prefs/window.js';

const [out, program] = ARGV;
const look = GLib.getenv('SPLITWAY_TEST_LOOK') ?? 'light';
const locale = GLib.build_filenamev([GLib.path_get_dirname(import.meta.url.slice('file://'.length)), '..', 'locale']);
const domain = Gettext.domain('splitway');
Gettext.bindtextdomain('splitway', locale);
const t = {gettext: domain.gettext, ngettext: domain.ngettext, pgettext: domain.pgettext};

const sleep = ms => new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
    resolve();
    return GLib.SOURCE_REMOVE;
}));

async function until(what, condition) {
    console.log(`step: ${what}`);
    for (let waited = 0; waited < 12000; waited += 50) {
        if (condition())
            return;
        await sleep(50);
    }
    throw new Error(`waited in vain for: ${what}`);
}

function check(what, condition) {
    if (!condition)
        throw new Error(`not so: ${what}`);
}

function* descendants(widget) {
    for (let child = widget.get_first_child(); child; child = child.get_next_sibling()) {
        yield child;
        yield* descendants(child);
    }
}

async function picture(window, name) {
    await sleep(500);
    const paintable = new Gtk.WidgetPaintable({widget: window});
    const [width, height] = [window.get_width(), window.get_height()];
    const snapshot = new Gtk.Snapshot();
    paintable.snapshot(snapshot, width, height);
    const texture = window.get_renderer().render_texture(snapshot.to_node(), null);
    texture.save_to_png(`${out}/prefs-${look}-${name}.png`);
}

async function run(window) {
    const {client, pages} = fillWindow(window, t, program);
    window.present();
    await until('the state', () => client.status?.rules.length === 5);
    const office = () => client.status.vpns.find(vpn => vpn.name === 'OFFICE');
    check('a group for each VPN', pages.vpns.groups.size === 2);
    const manage = name => pages.vpns.groups.get(client.status.vpns.find(vpn => vpn.name === name).id).managed.row;
    check('one over PPP cannot be managed', manage('OFFICE').sensitive && !manage('LAB').sensitive);
    check('and it says why', manage('LAB').subtitle.includes('PPP') && !manage('OFFICE').subtitle.includes('PPP'));
    let buttons = 0;
    for (const name of ['vpns', 'destinations', 'general', 'activity', 'diagnostics']) {
        window.set_visible_page(pages[name]);
        if (name === 'diagnostics')
            await until('the report', () => pages.diagnostics.report);
        await picture(window, name);
        // A button with only a picture needs a name for those who cannot see it.
        const silent = [...descendants(pages[name])].filter(widget => widget instanceof Gtk.Button &&
            widget.get_mapped() && widget.icon_name && !widget.tooltip_text);
        check(`every button of ${name} has a name`, silent.length === 0);
        buttons += [...descendants(pages[name])].filter(widget => widget instanceof Gtk.Button && widget.tooltip_text).length;
    }
    check('there were buttons to look at', buttons > 5);
    check('the report has no names', !pages.diagnostics.report.includes('OFFICE'));
    if (look !== 'light')
        return;

    window.set_visible_page(pages.destinations);
    pages.destinations.entry.text = 'nonsense';
    pages.destinations.entry.emit('apply');
    await sleep(500);
    check('a wrong text stays, to fix it', pages.destinations.entry.text === 'nonsense');
    await picture(window, 'problem');
    pages.destinations.entry.text = 'https://wiki.example.net/page';
    pages.destinations.entry.emit('apply');
    await until('the new destination', () => client.status.rules.length === 6);
    await until('an empty entry', () => pages.destinations.entry.text === '');
    await picture(window, 'added');

    const {id} = client.status.rules[0];
    const row = pages.destinations.rows.get(id);
    row.enabled.active = false;
    await until('the destination to turn off', () => client.status.rules[0].state === 'disabled');
    row.enabled.active = true;
    await until('the destination to turn on', () => client.status.rules[0].state !== 'disabled');
    row.remove.emit('clicked');
    await until('the destination to go', () => !client.status.rules.some(rule => rule.id === id));
    await picture(window, 'removed');

    pages.general.notifications.row.active = false;
    await until('notifications to turn off', () => client.status.notifications === false);

    // Not managing a VPN any more is asked first.
    window.set_visible_page(pages.vpns);
    const group = pages.vpns.groups.get(office().id);
    const dialog = () => window.get_visible_dialog();
    group.managed.row.active = false;
    await until('the question', dialog);
    await picture(window, 'question');
    dialog().close();
    await until('the switch to go back', () => group.managed.row.active);
    check('it is still managed', office().managed);
    group.managed.row.active = false;
    await until('the question again', dialog);
    // The dialog builds its own buttons, so look for the text in them.
    const button = () => [...descendants(dialog())]
        .filter(widget => widget instanceof Gtk.Label && widget.get_mapped() && widget.label === t.gettext('Stop managing'))
        .map(label => label.get_ancestor(Gtk.Button)).find(Boolean);
    await until('its button', button);
    button().emit('clicked');
    await until('it to be left alone', () => !office().managed);

    // The history tells all of it.
    await until('the history', () => pages.activity.list.get_row_at_index(4));
    window.set_visible_page(pages.activity);
    await picture(window, 'history');
    pages.activity.clear.emit('clicked');
    await until('the question', dialog);
    await picture(window, 'clear');
    const clear = [...descendants(dialog())]
        .filter(widget => widget instanceof Gtk.Label && widget.label === t.gettext('Clear'))
        .map(label => label.get_ancestor(Gtk.Button)).find(Boolean);
    clear.emit('clicked');
    await until('an empty list', () => !pages.activity.clear.sensitive);
    check('the history is gone', (await client.history()).changes.length === 0);
    check('the destinations are not', client.status.rules.length > 0);

    // Without a daemon there is a way to start it.
    GLib.file_set_contents(`${out}/stop`, '');
    await until('the daemon to go', () => !client.status);
    await sleep(300);
    check('a way to start it', pages.activity.stopped.get_mapped());
    check('nothing else on the page', !pages.activity.list.get_mapped());
    await picture(window, 'stopped');
}

const application = new Adw.Application({application_id: 'io.github.josegarridodigio.SplitwayTest'});
let status = 1;
application.connect('activate', () => {
    const schemes = {light: Adw.ColorScheme.FORCE_LIGHT, dark: Adw.ColorScheme.FORCE_DARK};
    application.style_manager.color_scheme = schemes[look] ?? Adw.ColorScheme.FORCE_LIGHT;
    const window = new Adw.PreferencesWindow({application});
    run(window).then(() => {
        status = 0;
    }, error => {
        printerr(`FAILED: ${error.message}\n${error.stack}`);
    }).finally(() => application.quit());
});
application.run([]);
System.exit(status);
