import {capture, collect} from './scroll.js';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Meta from 'gi://Meta';
import St from 'gi://St';
import {Extension, InjectionManager} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as MessageTray from 'resource:///org/gnome/shell/ui/messageTray.js';

// Other apps may ask for a visible picker. Only the child process launched
// here receives pixels. There is no API for unattended capture.
const iface = `<node><interface name="org.a5os.ScreenCapture">
    <method name="Select"><arg type="s" direction="in"/><arg type="s" direction="in"/></method>
</interface></node>`;

function describeMonitor(index, rect) {
    const manager = global.backend.get_monitor_manager();
    const connector = manager.get_monitors().map(m => m.get_connector())
        .find(name => manager.get_monitor_for_connector(name) === index);
    const windows = [];
    const workspace = global.workspace_manager.get_active_workspace();
    for (const w of global.display.sort_windows_by_stacking(workspace.list_windows())) {
        if (!w.showing_on_its_workspace() || w.is_skip_taskbar() ||
            w.get_window_type() === Meta.WindowType.DESKTOP)
            continue;
        const {x, y, width, height} = w.get_frame_rect();
        windows.push({x: x - rect.x, y: y - rect.y, width, height});
    }
    const [x, y] = global.get_pointer();
    return {connector, width: rect.width, height: rect.height, windows,
        pointer: [x - rect.x, y - rect.y]};
}

function exchange(process, bytes) {
    return new Promise((resolve, reject) => {
        process.communicate_async(bytes, null, (child, result) => {
            try {
                const [, output] = child.communicate_finish(result);
                if (!child.get_successful())
                    throw new Error('a5snap exited before completing the capture');
                resolve(output);
            } catch (e) {
                reject(e);
            }
        });
    });
}

export default class ScreenCapture extends Extension {
    enable() {
        this._lockdown = new Gio.Settings({schema_id: 'org.gnome.desktop.lockdown'});
        this._hooks = new InjectionManager();
        this._hooks.overrideMethod(Main.screenshotUI, 'open', original => async (...args) => {
            // GNOME supplies a mode for portal requests and screen recording.
            if (args.length || !this._available())
                return original.apply(Main.screenshotUI, args);
            try {
                if (this._session?.finish)
                    this._session.finish();
                else
                    await this._launch('smart', 'both');
            } catch (error) {
                console.error('a5snap could not start', error);
                return original.call(Main.screenshotUI);
            }
        });
        // During the map animation Wayland reports transformed coordinates
        // until the first pointer motion. Keep the picker pixel-aligned.
        this._hooks.overrideMethod(Main.wm, '_shouldAnimateActor', original => (actor, types) => {
            if (this._session?.pid && actor.meta_window.get_pid() === this._session.pid)
                return false;
            return original.call(Main.wm, actor, types);
        });
        this._bus = Gio.DBusExportedObject.wrapJSObject(iface, this);
        this._bus.export(Gio.DBus.session, '/org/a5os/ScreenCapture');
        this._monitors = Main.layoutManager.connect('monitors-changed', () => this._cancel());
    }

    _available() {
        return !Main.sessionMode.isLocked && !Main.sessionMode.isGreeter &&
            !Main.screenshotUI.visible && !this._lockdown.get_boolean('disable-save-to-disk') &&
            GLib.file_test('/usr/bin/a5snap', GLib.FileTest.IS_EXECUTABLE);
    }

    Select(mode, action) {
        if (!this._available() || !['smart', 'windows', 'region', 'scroll'].includes(mode) ||
            !['both', 'copy', 'save', 'edit'].includes(action))
            throw new Error('a5snap picker unavailable');
        this._launch(mode, action).catch(e => Main.notifyError('a5snap', e.message));
    }

    async _launch(mode, action, file = null) {
        if (this._session) {
            this._cancel();
            return;
        }
        const session = {};
        this._session = session;
        if (!file)
            this._source?.destroy();
        try {
            const launcher = new Gio.SubprocessLauncher({
                flags: Gio.SubprocessFlags.STDIN_PIPE | Gio.SubprocessFlags.STDOUT_PIPE,
            });
            let bytes;
            if (file) {
                bytes = await new Promise((resolve, reject) => {
                    file.load_bytes_async(null, (source, result) => {
                        try {
                            resolve(source.load_bytes_finish(result)[0]);
                        } catch (e) {
                            reject(e);
                        }
                    });
                });
            } else {
                const index = global.display.get_current_monitor();
                const rect = global.display.get_monitor_geometry(index);
                session.monitor = rect;
                const info = describeMonitor(index, rect);
                launcher.setenv('A5OS_CAPTURE_CONTEXT', JSON.stringify({...info, mode, action}), true);
            }
            if (session !== this._session || !this._available())
                return;
            session.child = launcher.spawnv(['/usr/bin/a5snap', file ? '--editor' : '--picker']);
            session.pid = Number(session.child.get_identifier());
            // GTK can initialize while Mutter reads the frame. The child
            // cannot display anything until it receives those pixels.
            const result = await exchange(session.child, bytes ?? capture(session.monitor));
            if (session === this._session && result.get_size() > 0)
                await this._finish(result, session);
        } catch (error) {
            if (session === this._session) {
                session.child?.force_exit();
                throw error;
            }
        } finally {
            if (session === this._session)
                this._session = null;
        }
    }

    async _finish(result, session) {
        const size = new DataView(GLib.Bytes.new_from_bytes(result, 0, 4).get_data().buffer).getUint32(0, true);
        const header = new TextDecoder().decode(GLib.Bytes.new_from_bytes(result, 4, size).get_data());
        const {path, error, scroll} = JSON.parse(header);
        if (scroll) {
            const worker = Gio.Subprocess.new(['/usr/bin/a5snap', '--stitch'],
                Gio.SubprocessFlags.STDIN_PIPE | Gio.SubprocessFlags.STDOUT_PIPE);
            session.child = worker;
            session.pid = Number(worker.get_identifier());
            try {
                const done = await collect(session, scroll, () => this._cancel(),
                    () => this._session === session && this._available());
                if (done && this._session === session) {
                    const image = await exchange(worker, new GLib.Bytes(new Uint8Array()));
                    if (this._session === session && image.get_size())
                        await this._finish(image, session);
                }
            } finally {
                worker.force_exit();
            }
            return;
        }
        const length = result.get_size() - 4 - size;
        if (length > 0) {
            const png = GLib.Bytes.new_from_bytes(result, 4 + size, length);
            St.Clipboard.get_default().set_content(St.ClipboardType.CLIPBOARD, 'image/png', png);
        }
        if (error) {
            Main.notifyError(length ? 'Copied, but could not save screenshot' : 'Could not save screenshot', error);
            return;
        }
        if (!path) {
            Main.notify('Screenshot copied');
            return;
        }
        const file = Gio.File.new_for_path(path);
        this._source?.destroy();
        const source = new MessageTray.Source({title: 'a5snap', iconName: 'a5snap'});
        this._source = source;
        source.connect('destroy', () => {
            if (this._source === source)
                this._source = null;
        });
        Main.messageTray.add(source);
        const notice = new MessageTray.Notification({
            source, gicon: new Gio.FileIcon({file}), isTransient: true,
            title: length ? 'Screenshot saved and copied' : 'Screenshot saved',
            body: file.get_basename(),
        });
        const open = () => Gio.AppInfo.launch_default_for_uri_async(file.get_uri(),
            global.create_app_launch_context(0, -1), null, (_app, result) => {
                try {
                    Gio.AppInfo.launch_default_for_uri_finish(result);
                } catch (e) {
                    Main.notifyError('a5snap', e.message);
                }
            });
        notice.connect('activated', open);
        notice.addAction('Open', open);
        notice.addAction('Edit', () => this._launch(null, null, file)
            .catch(e => Main.notifyError('a5snap', e.message)));
        source.addNotification(notice);
    }

    _cancel() {
        this._session?.wake?.();
        this._session?.child?.force_exit();
        this._session = null;
    }

    disable() {
        this._cancel();
        Main.layoutManager.disconnect(this._monitors);
        this._source?.destroy();
        this._bus.unexport();
        this._hooks.clear();
        this._lockdown = this._hooks = this._bus = null;
    }
}
