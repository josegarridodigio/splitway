// Words and icons for the state of things. Nothing here depends on GNOME Shell,
// so that the preferences and the tests can use it.
//
// `t` holds the translation functions: {gettext, ngettext}.

/** Which icon sums everything up: connected, degraded or disconnected. */
export function iconFor(status) {
    const managed = status?.vpns.filter(vpn => vpn.managed) ?? [];
    const healthy = managed.filter(vpn => vpn.health === 'healthy').length;
    const trouble = managed.some(vpn => ['unresponsive', 'auth-failed', 'needs-auth'].includes(vpn.health)) ||
        status?.rules.some(rule => rule.state === 'error');
    if (trouble || (healthy > 0 && healthy < managed.length))
        return 'degraded';
    return healthy > 0 ? 'connected' : 'disconnected';
}

/** What a screen reader says about the icon. */
export function iconDescription(status, t) {
    const {gettext: _} = t;
    if (!status)
        return _('Splitway is not running');
    return {
        connected: _('Splitway: connected'),
        degraded: _('Splitway: something needs attention'),
        disconnected: _('Splitway: disconnected'),
    }[iconFor(status)];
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
    case 'vpn-missing':
        return _('Its VPN no longer exists');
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
        'pending': [_('Waiting'), 'content-loading-symbolic', _('No address is known yet')],
        'conflict': [_('Conflict'), 'dialog-warning-symbolic', causeText(rule.cause, t)],
        'shadowed': ['Tailscale', 'dialog-information-symbolic', causeText(rule.cause, t)],
        'error': [_('Error'), 'dialog-error-symbolic', causeText(rule.cause, t)],
    }[rule.state] ?? [rule.state, 'dialog-question-symbolic', rule.detail];
    const [label, icon, explanation] = state;
    return {label, icon, explanation};
}

/** The state of a VPN, and whether its switch is on. */
export function vpnState(vpn, t) {
    const {gettext: _} = t;
    const label = {
        'off': _('Disconnected'),
        'connecting': _('Connecting…'),
        'needs-auth': _('Waiting for your password'),
        'healthy': _('Connected'),
        'unresponsive': _('Connected, but not answering'),
        'auth-failed': _('The password was rejected'),
    }[vpn.health] ?? vpn.health;
    return {label, on: !['off', 'auth-failed'].includes(vpn.health)};
}

/** The state of Tailscale, and whether its switch is on. */
export function tailscaleState(tailscale, t) {
    const {gettext: _} = t;
    if (tailscale.state === 'running' && tailscale.exit_node) {
        const text = _('All traffic goes through %s').replace('%s', () => tailscale.exit_node);
        return {label: text, on: true};
    }
    const label = {
        'stopped': _('Disconnected'),
        'needs-login': _('Log in from Tailscale'),
        'starting': _('Connecting…'),
        'running': _('Connected'),
    }[tailscale.state] ?? tailscale.state;
    return {label, on: tailscale.state !== 'stopped'};
}

/** Every error of the daemon, by its name on the bus. */
export function errorText(error, t) {
    const {gettext: _} = t;
    const texts = {
        Invalid: _('Write an address, a range, a domain or a wildcard such as *.example.com'),
        Forbidden: _('That destination has to stay on the local network'),
        Duplicate: _('That destination is already in the list, for another VPN'),
        UnknownVpn: _('That VPN no longer exists'),
        UnknownRule: _('That destination is no longer in the list'),
        UnknownProfile: _('That Tailscale profile no longer exists'),
        NothingToUndo: _('There is nothing to bring back'),
        NotAllowed: _('Your user may not control Tailscale'),
        NeedsConfirmation: _('This has to be confirmed'),
        NotRunning: _('Splitway is not running'),
        Storage: _('The configuration could not be saved'),
        Network: _('The network refused the change'),
        Tailscale: _('Tailscale refused the change'),
        Internal: _('Something unexpected happened'),
    };
    return texts[error.code] ?? texts.Internal;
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
        'auth-failed': {
            title: fill(_('%s rejected the password')),
            body: _('Connect it again from the menu to retry.'),
        },
    }[kind] ?? null;
}
