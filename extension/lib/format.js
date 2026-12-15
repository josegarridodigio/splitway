// Words and icons for the state of things. Nothing here depends on GNOME Shell,
// so that the preferences and the tests can use it.
//
// `t` holds the translation functions: {gettext, ngettext, pgettext}.

/** Which icon sums everything up: connected, everything, degraded or disconnected. */
export function iconFor(status) {
    const managed = status?.vpns.filter(vpn => vpn.managed) ?? [];
    const healthy = managed.filter(vpn => vpn.health === 'healthy').length;
    const trouble = managed.some(vpn => ['unresponsive', 'auth-failed', 'needs-auth'].includes(vpn.health)) ||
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
    const {gettext: _, pgettext} = t;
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
    case 'tailscale-address':
        return _('Only Tailscale reaches it: add it with an account of Tailscale');
    case 'tailscale-missing':
        return _('Tailscale is not installed');
    case 'profile-missing':
        return _('Its Tailscale profile no longer exists');
    case 'tailscale-login':
        return _('Log in from Tailscale');
    case 'tailscale-off':
        return pgettext('Tailscale', 'Off');
    case 'other-account':
        return fill(_('In use: %s'), cause.in_use);
    case 'out-of-reach':
        return fill(_('This account does not reach %s'), cause.address);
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

/** The name of a Tailscale profile, next to what it is. */
function profileName(id, tailscale) {
    const profile = tailscale?.profiles.find(p => p.id === id);
    return `Tailscale · ${profile?.label ?? id}`;
}

/** Everything a destination can go through, as `addRule` takes it. */
export function waysOut({vpns, tailscale}) {
    const managed = vpns.filter(vpn => vpn.managed).map(({id, name}) => ({kind: 'vpn', id, label: name}));
    const profiles = (tailscale?.profiles ?? [])
        .map(({id}) => ({kind: 'tailscale', id, label: profileName(id, tailscale)}));
    return [...managed, ...profiles].map(way => ({...way, key: `${way.kind}:${way.id}`}));
}

/** What to say about a new rule that was accepted with warnings. */
export function warningText(way, t) {
    const {gettext: _} = t;
    return way.kind === 'tailscale'
        ? _('Added. Using the address does not turn Tailscale on: for that, add its name')
        : _('Added. It overlaps your local network, which keeps its own addresses');
}

/** The state of a rule: a word, an icon, and an explanation when one helps. */
export function ruleState(rule, {vpns, tailscale}, t) {
    const {gettext: _} = t;
    const vpn = vpns.find(v => v.id === rule.vpn)?.name ?? _('missing VPN');
    const profile = rule.tailscale ? profileName(rule.tailscale, tailscale) : '';
    const state = {
        'disabled': [_('Off'), 'media-playback-pause-symbolic', null],
        'via-vpn': [vpn, 'object-select-symbolic', null],
        'via-tailscale': [profile, 'object-select-symbolic', null],
        'standby': [profile, 'media-playback-stop-symbolic', `${causeText(rule.cause, t)} · ${profile}`],
        'direct': [_('Direct'), 'network-transmit-receive-symbolic', null],
        'pending': [_('Waiting'), 'content-loading-symbolic', _('No address is known yet')],
        'conflict': [_('Conflict'), 'dialog-warning-symbolic', causeText(rule.cause, t)],
        'shadowed': ['Tailscale', 'dialog-information-symbolic', causeText(rule.cause, t)],
        'error': [_('Error'), 'dialog-error-symbolic', causeText(rule.cause, t)],
    }[rule.state] ?? [rule.state, 'dialog-question-symbolic', rule.detail];
    const [label, icon, explanation] = state;
    return {label, icon, explanation};
}

/** Everything about a rule in one line, under its target. */
export function ruleLine(rule, status, t) {
    const {label, explanation} = ruleState(rule, status, t);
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
        OnlyTailscale: _('Only Tailscale reaches that destination: choose one of its accounts below'),
        TailscaleRange: _('With Tailscale, write a name or a single address'),
        Duplicate: _('That destination is already in the list, with another way out'),
        UnknownVpn: _('That VPN no longer exists'),
        UnknownRule: _('That destination is no longer in the list'),
        UnknownProfile: _('That Tailscale profile no longer exists'),
        NothingToUndo: _('There is nothing to bring back'),
        NotManaged: _('Splitway does not manage that VPN'),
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
        'traffic-all': [fill(_('All traffic through %s')), 'network-workgroup-symbolic'],
        'traffic-chosen': [fill(_('Only the chosen destinations through %s')), 'view-list-symbolic'],
        'tailscale-connect': [fill(_('Turned on Tailscale with %s')), 'network-vpn-symbolic'],
        'on-demand-on': [_('Tailscale turns on when it is needed'), 'preferences-system-symbolic'],
        'on-demand-off': [_('Tailscale no longer turns on by itself'), 'preferences-system-symbolic'],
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
        'on-demand': _('Splitway, on opening a destination'),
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
export function noticeText({kind, name, destination, in_use: inUse}, t) {
    const {gettext: _} = t;
    const fill = (text, ...values) => {
        values = values.length > 0 ? values : [name];
        return text.replace(/%s/g, () => values.shift());
    };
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
        'tailscale-on': {
            title: _('Tailscale is on'),
            body: fill(_('%s goes through %s.'), destination, name),
        },
        'tailscale-needed': {
            title: fill(_('%s needs Tailscale'), destination),
            body: inUse
                ? fill(_('It works with %s. Changing cuts the connections of %s.'), name, inUse)
                : fill(_('It works with %s.'), name),
            button: inUse ? _('Change') : _('Turn on'),
        },
        'auth-failed': {
            title: fill(_('%s rejected the password')),
            body: _('Connect it again from the menu to retry.'),
        },
    }[kind] ?? null;
}
