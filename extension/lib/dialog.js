// A question before something that can cut the connection.

import Clutter from 'gi://Clutter';

import * as Dialog from 'resource:///org/gnome/shell/ui/dialog.js';
import * as ModalDialog from 'resource:///org/gnome/shell/ui/modalDialog.js';

/** Asks, and calls `onAccept` only if the user agrees. */
export function confirm({title, description, accept, cancel, onAccept}) {
    const dialog = new ModalDialog.ModalDialog();
    dialog.contentLayout.add_child(new Dialog.MessageDialogContent({title, description}));
    dialog.setButtons([
        {label: cancel, action: () => dialog.close(), key: Clutter.KEY_Escape},
        {
            label: accept,
            default: true,
            action: () => {
                dialog.close();
                onAccept();
            },
        },
    ]);
    dialog.open();
    return dialog;
}
