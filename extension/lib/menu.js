// The button in the top bar and its menu.

import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import GObject from 'gi://GObject';
import St from 'gi://St';

import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

import {Adder} from './adder.js';
import {Choices} from './choices.js';
import {confirm} from './dialog.js';
import {errorText, iconDescription, iconFor, tailscaleState, trafficOptions, vpnState} from './format.js';
import {Problem} from './problem.js';
import {DIM, RuleList} from './rules.js';

const UNDO_SECONDS = 8;

/** A switch with the state written under its name. */
const StateSwitch = GObject.registerClass(
class StateSwitch extends PopupMenu.PopupSwitchMenuItem {
    _init(onToggle) {
        super._init('', false, {style_class: 'splitway-switch'});
        this._state = new St.Label({opacity: DIM, y_align: Clutter.ActorAlign.CENTER});
        this.insert_child_above(this._state, this.label);
        this._following = false;
        this._busy = false;
        this.connect('toggled', (_item, on) => {
            if (!this._following)
                this._ask(onToggle, on);
        });
    }

    // Until there is an answer the switch stays where the user put it.
    async _ask(onToggle, on) {
        this._busy = true;
        await onToggle(on);
        this._busy = false;
    }

    // Keeps the menu open, to see what happens.
    activate() {
        this.toggle();
    }

    follow(name, {label, on}) {
        this.label.text = name;
        this._state.text = label;
        this.accessible_name = `${name}, ${label}`;
        if (this._busy)
            return;
        this._following = true;
        this.setToggleState(on);
        this._following = false;
    }
});

export const Indicator = GObject.registerClass(
class Indicator extends PanelMenu.Button {
    _init({client, icons, t, openPreferences}) {
        super._init(0.5, 'Splitway');
        this._client = client;
        this._icons = icons;
        this._t = t;
        this._vpns = new Map();
        this._dialog = null;
        this._undoId = 0;
        this._offered = null;
        const {gettext: _} = t;

        this._icon = new St.Icon({style_class: 'system-status-icon'});
        this.add_child(this._icon);
        this.menu.box.add_style_class_name('splitway-menu');

        this._stopped = new PopupMenu.PopupMenuSection();
        this._stopped.addMenuItem(new PopupMenu.PopupMenuItem(_('Splitway is not running'), {reactive: false}));
        this._stopped.addAction(_('Start it'), () => this._try(() => client.startDaemon()));
        this.menu.addMenuItem(this._stopped);

        this._running = new PopupMenu.PopupMenuSection();
        this.menu.addMenuItem(this._running);
        this._vpnSection = new PopupMenu.PopupMenuSection();
        this._running.addMenuItem(this._vpnSection);
        this._offers = new PopupMenu.PopupMenuSection();
        this._running.addMenuItem(this._offers);
        this._running.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());

        this._rules = new RuleList(t, id => this._removeRule(id));
        this._running.addMenuItem(this._rules.section);
        this._undo = new PopupMenu.PopupImageMenuItem(_('Undo'), 'edit-undo-symbolic');
        this._undo.activate = () => {
            this._hideUndo();
            this._try(() => client.undoRemove());
        };
        this._undo.visible = false;
        this._running.addMenuItem(this._undo);
        this._adder = new Adder(client, t, id => this._rules.reveal(id));
        this._running.addMenuItem(this._adder.section);

        this._separator = new PopupMenu.PopupSeparatorMenuItem();
        this._running.addMenuItem(this._separator);
        this._tailscale = new PopupMenu.PopupMenuSection();
        this._tailscaleSwitch = new StateSwitch(on => this._try(() => client.setTailscaleOn(on)));
        this._tailscale.addMenuItem(this._tailscaleSwitch);
        this._profiles = new Choices();
        this._profiles.connect('chosen', (_item, id) => this._switchProfile(id));
        this._tailscale.addMenuItem(this._profiles);
        this._running.addMenuItem(this._tailscale);

        this._problem = new Problem();
        this.menu.addMenuItem(this._problem);
        this.menu.addMenuItem(new PopupMenu.PopupSeparatorMenuItem());
        this.menu.addAction(_('Splitway Settings'), openPreferences);
        // The menu shares out any spare pixel among its rows. While a list opens
        // there is a different one in each frame, and everything would tremble.
        for (const section of [this.menu, this._running, this._vpnSection, this._tailscale, this._adder.section])
            section.box.get_children().forEach(row => row.set_y_expand(false));

        this.menu.connect('open-state-changed', (_menu, open) => {
            if (!open)
                this._problem.say(null);
        });
        this._changedId = client.connect('changed', () => this._update());
        this._update();
    }

    destroy() {
        this._hideUndo();
        this._client.disconnect(this._changedId);
        this._dialog?.destroy();
        this._rules.destroy();
        this._adder.destroy();
        super.destroy();
    }

    _update() {
        const {status} = this._client;
        this._icon.gicon = this._icons[iconFor(status)];
        this.accessible_name = iconDescription(status, this._t);
        this._stopped.actor.visible = !status;
        this._running.actor.visible = !!status;
        if (!status)
            return;
        this._updateVpns(status.vpns);
        this._rules.update(status);
        this._adder.update(status);
        this._updateTailscale(status.tailscale);
        if (!status.can_undo)
            this._hideUndo();
    }

    _updateVpns(vpns) {
        const {gettext: _} = this._t;
        const managed = vpns.filter(vpn => vpn.managed);
        for (const [id, rows] of this._vpns) {
            if (!managed.some(vpn => vpn.id === id)) {
                rows.power.destroy();
                rows.traffic.destroy();
                this._vpns.delete(id);
            }
        }
        for (const vpn of managed) {
            const {power, traffic} = this._vpns.get(vpn.id) ?? this._addVpn(vpn.id);
            power.follow(vpn.name, vpnState(vpn, this._t));
            const options = trafficOptions(this._t);
            traffic.label.text = options.find(option => option.id === vpn.traffic).label;
            traffic.accessible_name = _('Traffic through %s: %s').replace('%s', () => vpn.name)
                .replace('%s', () => traffic.label.text);
            traffic.update(options, vpn.traffic);
        }

        // Only until the first one is managed; afterwards, from the preferences.
        this._updateOffers(managed.length > 0 ? null : vpns);
    }

    _addVpn(id) {
        const power = new StateSwitch(on => this._try(() => this._client.setVpnOn(id, on)));
        const traffic = new Choices();
        traffic.connect('chosen', (_item, mode) => this._try(() => this._client.setVpnAllTraffic(id, mode === 'all')));
        for (const row of [power, traffic]) {
            this._vpnSection.addMenuItem(row);
            row.set_y_expand(false);
        }
        const rows = {power, traffic};
        this._vpns.set(id, rows);
        return rows;
    }

    _updateOffers(vpns) {
        const {gettext: _} = this._t;
        const wanted = JSON.stringify(vpns?.map(({id, name, supported}) => [id, name, supported]) ?? null);
        if (wanted === this._offered)
            return;
        this._offered = wanted;
        this._offers.removeAll();
        const usable = vpns?.filter(vpn => vpn.supported) ?? [];
        if (vpns && usable.length === 0) {
            const text = vpns.length === 0
                ? _('Add a VPN in GNOME Settings to begin')
                : _('Your VPNs run over PPP and cannot be managed');
            this._offers.addMenuItem(new PopupMenu.PopupMenuItem(text, {reactive: false}));
        }
        for (const vpn of usable) {
            const text = _('Use %s only for chosen sites…').replace('%s', () => vpn.name);
            this._offers.addAction(text, () => this._offer(vpn));
        }
    }

    _offer(vpn) {
        const {gettext: _} = this._t;
        this._ask({
            title: _('Use %s only for chosen sites?').replace('%s', () => vpn.name),
            description: _('Splitway will stop this VPN from carrying all traffic and reconnect it. You can undo this in Settings.'),
            accept: _('Continue'),
            onAccept: () => this._try(async () => {
                await this._client.setVpnConfig(
                    vpn.id, {managed: true, connect_at_login: true, reconnect: true});
                // It may have been off, and the user has just chosen to use it.
                await this._client.setVpnOn(vpn.id, true);
            }),
        });
    }

    _updateTailscale(tailscale) {
        const {gettext: _} = this._t;
        this._tailscale.actor.visible = !!tailscale;
        this._separator.visible = !!tailscale;
        if (!tailscale)
            return;
        this._tailscaleSwitch.follow('Tailscale', tailscaleState(tailscale, this._t));
        this._tailscaleSwitch.setSensitive(tailscale.can_control);
        const {profiles} = tailscale;
        this._profiles.visible = profiles.length > 1 && tailscale.can_switch;
        this._profiles.setSensitive(tailscale.can_control && tailscale.state !== 'starting');
        const active = profiles.find(profile => profile.active);
        this._profiles.label.text = active?.label ?? _('Choose a profile');
        this._profiles.update(profiles.map(({id, label}) => ({id, label})), active?.id);
    }

    _switchProfile(id) {
        const {gettext: _} = this._t;
        const profile = this._client.status.tailscale.profiles.find(p => p.id === id);
        this._ask({
            title: _('Change to %s?').replace('%s', () => profile.label),
            description: _('Every connection of the current Tailscale profile will be cut.'),
            accept: _('Change'),
            onAccept: () => this._try(() => this._client.switchTailscale(id)),
        });
    }

    async _removeRule(id) {
        if (!await this._try(() => this._client.removeRule(id)))
            return;
        this._undo.visible = true;
        if (this._undoId)
            GLib.source_remove(this._undoId);
        this._undoId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, UNDO_SECONDS, () => {
            this._undoId = 0;
            this._undo.visible = false;
            return GLib.SOURCE_REMOVE;
        });
    }

    _hideUndo() {
        this._undo.visible = false;
        if (this._undoId)
            GLib.source_remove(this._undoId);
        this._undoId = 0;
    }

    _ask(question) {
        const {gettext: _} = this._t;
        this.menu.close();
        this._dialog = confirm({cancel: _('Cancel'), ...question});
        this._dialog.connect('destroy', () => {
            this._dialog = null;
        });
    }

    /** Does something and shows what went wrong. Returns whether it worked. */
    async _try(action) {
        this._problem.say(null);
        try {
            await action();
            return true;
        } catch (error) {
            if (error.code === 'Cancelled')
                return false;
            this._problem.say(errorText(error, this._t));
            // Puts every switch back where it really is.
            this._update();
            return false;
        }
    }
});
