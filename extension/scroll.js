import A5Capture from 'gi://A5Capture?version=1.0';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import GLibUnix from 'gi://GLibUnix';
import St from 'gi://St';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

function delay(session, ms) {
    return new Promise(resolve => {
        const timeout = GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
            session.wake = null;
            resolve();
            return GLib.SOURCE_REMOVE;
        });
        session.wake = () => {
            GLib.Source.remove(timeout);
            session.wake = null;
            resolve();
        };
    });
}

// Read exactly the requested monitor or scrolling region. Keep pixels out
// of JS arrays and let GIO transfer the owned frame on the private pipe.
export function capture({x, y, width, height}) {
    const bytes = A5Capture.frame(global.stage, x, y, width, height);
    if (!bytes)
        throw new Error('Could not capture the selected display');
    return bytes;
}

async function sample(pipe, rect) {
    const input = Gio.MemoryInputStream.new_from_bytes(capture(rect));
    // Backpressure keeps at most one frame in Shell. The Rust worker reads
    // consecutive frames and opens the editor when its input closes.
    await new Promise((resolve, reject) => {
        pipe.splice_async(input, Gio.OutputStreamSpliceFlags.CLOSE_SOURCE, GLib.PRIORITY_DEFAULT,
            null, (output, result) => {
                try {
                    resolve(output.splice_finish(result));
                } catch (e) {
                    reject(e);
                }
            });
    });
}

export async function collect(session, region, cancel, available) {
    const monitor = session.monitor;
    const rect = {...region, x: monitor.x + region.x, y: monitor.y + region.y};
    const above = region.y >= 58;
    if (region.width < 32 || region.height < 64 ||
        (!above && region.y + region.height > monitor.height - 58)) {
        Main.notify('Select a scrolling region', 'Leave room above or below for the Done button.');
        return false;
    }

    const outline = new St.Widget({
        style: 'border: 2px solid #ff453f;', reactive: false,
        x: rect.x - 2, y: rect.y - 2, width: rect.width + 4, height: rect.height + 4,
    });
    const bar = new St.BoxLayout({
        style: 'background-color: #22242d; color: white; border-radius: 12px; padding: 6px; spacing: 10px;',
        y: above ? rect.y - 54 : rect.y + rect.height + 6, height: 48,
    });
    const label = new St.Label({text: 'Scroll down slowly', style: 'padding: 7px 10px;'});
    bar.add_child(label);
    let done = false;
    session.finish = () => {
        done = true;
        session.wake?.();
    };
    for (const [name, callback] of [['Done', session.finish], ['Cancel', cancel]]) {
        const button = new St.Button({label: name, can_focus: true,
            style: `background-color: ${name === 'Done' ? '#c92c3f' : '#414452'}; border-radius: 8px; padding: 6px 15px;`});
        button.connect('clicked', callback);
        bar.add_child(button);
    }
    Main.uiGroup.add_child(outline);
    Main.uiGroup.add_child(bar);
    const [, width] = bar.get_preferred_width(-1);
    bar.x = monitor.x + Math.round((monitor.width - width) / 2);
    try {
        // Wait for the frozen picker to unmap. Stop on session changes, lost
        // controls or a two-minute timeout, even if the user walks away.
        const end = GLib.get_monotonic_time() + 120 * GLib.USEC_PER_SEC;
        // Unlike communicate_async, splice_async does not set O_NONBLOCK.
        // A partial write could otherwise stall Shell while the worker is
        // waiting for Shell to complete its Wayland connection.
        const pipe = session.child.get_stdin_pipe();
        GLibUnix.set_fd_nonblocking(pipe.get_fd(), true);
        // Fall back to the timer if the monitor stops drawing.
        const painted = global.stage.connect('after-paint', () => session.wake?.());
        await delay(session, 320);
        global.stage.disconnect(painted);
        while (available() && bar.mapped && GLib.get_monotonic_time() < end) {
            await sample(pipe, rect);
            if (done)
                return true;
            await delay(session, 180);
        }
        return false;
    } finally {
        session.finish = null;
        bar.destroy();
        outline.destroy();
    }
}
