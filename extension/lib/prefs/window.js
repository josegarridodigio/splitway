// Puts the preferences together. It does not depend on GNOME's extension
// tools, so that the tests can open it on its own.

import {SplitwayClient} from '../client.js';
import {ActivityPage} from './activity.js';
import {Context} from './common.js';
import {DestinationsPage} from './destinations.js';
import {DiagnosticsPage} from './diagnostics.js';
import {GeneralPage} from './general.js';
import {VpnsPage} from './vpns.js';

/** Fills a window with the preferences, for as long as it is open. */
export function fillWindow(window, t, program) {
    const client = new SplitwayClient('menu');
    const context = new Context(window, client, t);
    const pages = {
        vpns: new VpnsPage(context),
        destinations: new DestinationsPage(context),
        general: new GeneralPage(context),
        activity: new ActivityPage(context),
        diagnostics: new DiagnosticsPage(context, program),
    };
    Object.values(pages).forEach(page => window.add(page));
    const followers = [pages.vpns, pages.destinations, pages.general, pages.activity];
    const update = () => followers.forEach(page => page.follow(client.status));
    client.connect('changed', update);
    update();
    window.search_enabled = true;
    window.set_default_size(720, 720);
    window.connect('close-request', () => {
        client.destroy();
        return false;
    });
    return {client, pages};
}
