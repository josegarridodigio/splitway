// Words and icons for the state of things. Nothing here depends on GNOME Shell,
// so that the preferences and the tests can use it.
//
// `t` holds the translation functions: {gettext, ngettext, pgettext}.

/** Which icon sums everything up: connected, everything, degraded or disconnected. */
export function iconFor(status) {
    const managed = status?.vpns.filter(vpn => vpn.managed) ?? [];
    const healthy = managed.filter(vpn => vpn.health === 'healthy').length;
    const trouble = managed.some(vpn => ['unresponsive', 'auth-failed', 'needs-auth', 'unsupported'].includes(vpn.health)) ||
        status?.rules.some(rule => rule.state === 'error');
    if (trouble || (healthy > 0 && healthy < managed.length))
        return 'degraded';
    if (managed.some(vpn => vpn.carries_all))
        return 'everything';
    return healthy > 0 ? 'connected' : 'disconnected';
}

/** What a screen reader says about the icon. */
export function iconDescription(status, t) {
    const {gettext: _} = t;
    if (!status)
        return _('Splitway is not running');
    return {
        connected: _('Splitway: connected'),
        everything: _('Splitway: all traffic goes through the VPN'),
        degraded: _('Splitway: something needs attention'),
        disconnected: _('Splitway: disconnected'),
    }[iconFor(status)];
}

/** Where goes what is not in the list. */
export function restText({vpns, rules}, t) {
    const {gettext: _} = t;
    const all = vpns.find(vpn => vpn.carries_all);
    if (all)
        return _('All traffic goes through %s').replace('%s', () => all.name);
    return rules.length > 0 ? _('Everything else goes out directly') : _('Everything goes out directly');
}

/** The target as people write it: without the prefix of a single address. */
export function targetText(rule) {
    return rule.target.replace(/^([\d.]+)\/32$|^([\da-f:]+)\/128$/i, '$1$2');
}

/** The addresses of a rule in a few characters. Empty if its target says it all. */
export function ruleSummary(rule, t) {
    const {ngettext} = t;
    const {addresses} = rule;
    if (addresses.length === 0 || /\/\d+$/.test(rule.target))
        return '';
    if (addresses.length === 1)
        return addresses[0];
    return ngettext('%d address', '%d addresses', addresses.length).replace('%d', addresses.length);
}

/** Why a rule is not doing what it says. */
export function causeText(cause, t) {
    const {gettext: _} = t;
    const fill = (text, ...values) => text.replace(/%s/g, () => values.shift());
    switch (cause?.kind) {
    case 'earlier-rule':
        return fill(_('%s already sends the same addresses through %s'), cause.target, cause.vpn);
    case 'too-many-addresses':
        return _('Its VPN has reached the limit of addresses');
    case 'local-address':
        return fill(_('It leads to %s, which has to stay on the local network'), cause.address);
    case 'other-vpn':
        return fill(_('Its VPN is off: it goes through %s'), cause.vpn);
    case 'vpn-missing':
        return _('Its VPN no longer exists');
    case 'tailscale-address':
        return _('Not needed: turn on Tailscale to reach it');
    case 'tailscale':
        return _('Tailscale already takes care of it');
    case 'exit-node':
        return fill(_('Tailscale sends all traffic through %s'), cause.node);
    case 'other-interface':
        return fill(_('%s leaves through %s'), cause.address, cause.interface);
    case 'no-route':
        return fill(_('%s has no route'), cause.address);
    default:
        return null;
    }
}

/** The state of a rule: a word, an icon, and an explanation when one helps. */
export function ruleState(rule, vpns, t) {
    const {gettext: _} = t;
    const vpn = vpns.find(v => v.id === rule.vpn)?.name ?? _('missing VPN');
    const state = {
        'disabled': [_('Off'), 'media-playback-pause-symbolic', null],
        'via-vpn': [vpn, 'object-select-symbolic', null],
        'direct': [_('Direct'), 'network-transmit-receive-symbolic', null],
        'other-vpn': [_('Another VPN'), 'network-vpn-symbolic', causeText(rule.cause, t)],
        'pending': [_('Waiting'), 'content-loading-symbolic', _('No address is known yet')],
        'conflict': [_('Conflict'), 'dialog-warning-symbolic', causeText(rule.cause, t)],
        'shadowed': ['Tailscale', 'dialog-information-symbolic', causeText(rule.cause, t)],
        'error': [_('Error'), 'dialog-error-symbolic', causeText(rule.cause, t)],
    }[rule.state] ?? [rule.state, 'dialog-question-symbolic', rule.detail];
    const [label, icon, explanation] = state;
    return {label, icon, explanation};
}

/** Everything about a rule in one line, under its target. */
export function ruleLine(rule, vpns, t) {
    const {label, explanation} = ruleState(rule, vpns, t);
    return [explanation ?? label, ruleSummary(rule, t)].filter(Boolean).join(' · ');
}

/** The state of a VPN, and whether its switch is on. */
export function vpnState(vpn, t) {
    const {gettext: _} = t;
    const label = {
        'off': _('Disconnected'),
        'connecting': _('Connecting…'),
        'disconnecting': _('Disconnecting…'),
        'needs-auth': _('Waiting for your password'),
        'healthy': _('Connected'),
        'unresponsive': _('Connected, but not answering'),
        'auth-failed': _('The password was rejected'),
        'unsupported': _('Connected, but its routes cannot be chosen'),
    }[vpn.health] ?? vpn.health;
    return {label, on: !['off', 'disconnecting', 'auth-failed'].includes(vpn.health)};
}

/** What can go through a VPN, in the order to offer it. */
export function trafficOptions(t) {
    const {gettext: _} = t;
    return [
        {id: 'chosen', label: _('Only the chosen destinations')},
        {id: 'all', label: _('All traffic')},
    ];
}

/** The state of Tailscale, and whether its switch is on. */
export function tailscaleState(tailscale, t) {
    const {gettext: _, pgettext} = t;
    if (tailscale.state === 'running' && tailscale.exit_node) {
        const text = _('All traffic goes through %s').replace('%s', () => tailscale.exit_node);
        return {label: text, on: true};
    }
    const label = {
        'stopped': pgettext('Tailscale', 'Disconnected'),
        'stopping': _('Disconnecting…'),
        'needs-login': _('Log in from Tailscale'),
        'starting': _('Connecting…'),
        'running': pgettext('Tailscale', 'Connected'),
    }[tailscale.state] ?? tailscale.state;
    return {label, on: !['stopped', 'stopping'].includes(tailscale.state)};
}

/** Every error of the daemon, by its name on the bus. */
export function errorText(error, t) {
    const {gettext: _} = t;
    const texts = {
        Invalid: _('Write an address, a range, a domain or a wildcard such as *.example.com'),
        Forbidden: _('That destination has to stay on the local network'),
        OnlyTailscale: _('No need to add it: it works while Tailscale is on'),
        Duplicate: _('That destination is already in the list, for another VPN'),
        UnknownVpn: _('That VPN no longer exists'),
        UnknownRule: _('That destination is no longer in the list'),
        UnknownProfile: _('That Tailscale profile no longer exists'),
        NothingToUndo: _('There is nothing to bring back'),
        NotManaged: _('Splitway does not manage that VPN'),
        Unsupported: _('Splitway cannot choose the routes of a VPN over PPP, such as L2TP'),
        NotAllowed: _('Your user may not control Tailscale'),
        NeedsConfirmation: _('This has to be confirmed'),
        NotRunning: _('Splitway is not running'),
        Storage: _('The configuration could not be saved'),
        Network: _('The network refused the change'),
        Tailscale: _('Tailscale refused the change'),
        Service: _('The system could not start or change the service'),
        Internal: _('Something unexpected happened'),
    };
    return texts[error.code] ?? texts.Internal;
}

/** One line of the history: what, with which icon, and who. */
export function activityText(change, t) {
    const {gettext: _} = t;
    const fill = text => text.replace('%s', () => change.detail);
    const [title, icon] = {
        'rule-add': [fill(_('Added %s')), 'list-add-symbolic'],
        'rule-remove': [fill(_('Removed %s')), 'user-trash-symbolic'],
        'rule-undo': [fill(_('Brought back %s')), 'edit-undo-symbolic'],
        'rule-enable': [fill(_('Turned on %s')), 'object-select-symbolic'],
        'rule-disable': [fill(_('Turned off %s')), 'media-playback-pause-symbolic'],
        'vpn-on': [fill(_('Connected %s')), 'network-vpn-symbolic'],
        'vpn-off': [fill(_('Disconnected %s')), 'network-vpn-disconnected-symbolic'],
        'vpn-set': [fill(_('Changed the settings of %s')), 'preferences-system-symbolic'],
        'vpn-release': [fill(_('Stopped managing %s, which runs over PPP')), 'preferences-system-symbolic'],
        'traffic-all': [fill(_('All traffic through %s')), 'network-workgroup-symbolic'],
        'traffic-chosen': [fill(_('Only the chosen destinations through %s')), 'view-list-symbolic'],
        'notifications-on': [_('Turned on notifications'), 'preferences-system-symbolic'],
        'notifications-off': [_('Turned off notifications'), 'preferences-system-symbolic'],
        'config-apply': [_('Replaced the whole configuration'), 'document-save-symbolic'],
        'tailscale-on': [_('Turned on Tailscale'), 'network-vpn-symbolic'],
        'tailscale-off': [_('Turned off Tailscale'), 'network-vpn-disconnected-symbolic'],
        'tailscale-switch': [fill(_('Changed the Tailscale profile to %s')), 'system-users-symbolic'],
    }[change.action] ?? [`${change.action} ${change.detail}`, 'dialog-question-symbolic'];
    const origin = {
        menu: _('You, from the desktop'),
        cli: _('Command line'),
        mcp: _('AI agent'),
        system: _('The network menu'),
        daemon: 'Splitway',
    }[change.origin] ?? _('Another program');
    return {title, icon, origin};
}

/** How long ago something happened. */
export function agoText(seconds, t) {
    const {gettext: _, ngettext} = t;
    const minutes = Math.floor(seconds / 60);
    const hours = Math.floor(minutes / 60);
    const days = Math.floor(hours / 24);
    if (minutes < 1)
        return _('Just now');
    if (hours < 1)
        return ngettext('%d minute ago', '%d minutes ago', minutes).replace('%d', minutes);
    if (days < 1)
        return ngettext('%d hour ago', '%d hours ago', hours).replace('%d', hours);
    return ngettext('%d day ago', '%d days ago', days).replace('%d', days);
}

/** The notification for an event of the daemon, or null if it is unknown. */
export function noticeText(kind, vpn, t) {
    const {gettext: _} = t;
    const fill = text => text.replace('%s', () => vpn);
    return {
        'vpn-lost': {
            title: fill(_('%s is down')),
            body: _('Its destinations now go out directly.'),
        },
        'vpn-back': {
            title: fill(_('%s is back')),
            body: _('Its destinations go through it again.'),
        },
        'all-traffic': {
            title: fill(_('All traffic goes through %s')),
            body: _('You turned it on from the system menu. Splitway can go back to the chosen destinations.'),
        },
        'auth-failed': {
            title: fill(_('%s rejected the password')),
            body: _('Connect it again from the menu to retry.'),
        },
    }[kind] ?? null;
}
