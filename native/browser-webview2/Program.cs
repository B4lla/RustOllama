using System.Diagnostics;
using System.Text;
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;

internal static class Program
{
    private const string PreviewScheme = "rustollama-preview";
    private const string PreviewUrl = PreviewScheme + "://local/source";

    [STAThread]
    private static int Main(string[] args)
    {
        try
        {
            if (args.Length > 0 && args[0] == "--context-confirm")
                return ContextConfirmation.Run(args);
            if (args.Length > 0 && args[0] is ("--remote-confirm" or "--verify-remote-confirm"))
                return RemoteConfirmation.Run(args);
            if (args.Length > 0 && args[0] is ("--remote-dns" or "--remote-get" or "--remote-html-get" or "--remote-json-get"))
                return RemoteText.Run(args);
            if (args is ["--workspace-listeners", var root])
                return LoopbackOwner.Discover(root);
            if (args is ["--workspace-launch", var review, var reviewSha])
                return WorkspaceLaunch.Run(review, reviewSha);
            if (args.Length > 0 && args[0] is ("--loopback-review" or "--loopback-check"))
                return LoopbackOwner.Run(args);
            if (args is ["--runtime-available"])
            {
                return RuntimeAvailable() ? 0 : 5;
            }
            bool visual = args is ["--static-preview"] or ["--static-smoke"] or ["--verify-static"]
                or ["--session-static-preview"] or ["--session-static-smoke"] or ["--capture-static"];
            bool capture = args is ["--capture-preview"] or ["--capture-static"];
            if (capture && !Console.IsOutputRedirected)
                throw new InvalidDataException("Capture requires a redirected output stream.");
            bool owned = args is ["--session-preview"] or ["--session-smoke"]
                or ["--session-static-preview"] or ["--session-static-smoke"];
            if (!owned && !capture && !visual && args is not [] && args is not ["--verify-frame"] && args is not ["--render-smoke"])
                return 2;
            if (!Console.IsInputRedirected)
                throw new InvalidDataException("Supply a reviewed frame through stdin.");
            using Stream input = Console.OpenStandardInput();
            var payload = (owned ? Frame.ReadSessionAsync(input) : Frame.ReadAsync(input))
                .WaitAsync(TimeSpan.FromSeconds(11)).GetAwaiter().GetResult();
            string html = visual ? StaticArtifact.Parse(payload) : Frame.Parse(payload).Html();
            if (args is ["--verify-static"])
            {
                Console.WriteLine("PASS: verified restricted static artifact");
                return 0;
            }
            if (args is ["--verify-frame"])
            {
                if (!html.Contains(Frame.Policy, StringComparison.Ordinal)
                    || html.Contains("<script", StringComparison.OrdinalIgnoreCase)
                    || html.Contains("<iframe", StringComparison.OrdinalIgnoreCase)
                    || html.Contains("<a ", StringComparison.OrdinalIgnoreCase)
                    || html.Contains("<img ", StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException("Unexpected active markup.");
                Console.WriteLine("PASS: verified inert WebView2 source frame");
                return 0;
            }
            if (Environment.GetEnvironmentVariables().Keys.Cast<string>()
                .Any(k => k.StartsWith("WEBVIEW2_", StringComparison.OrdinalIgnoreCase)))
                throw new InvalidOperationException("WebView2 overrides are not accepted.");
            if (!RuntimeAvailable())
            {
                Console.Error.WriteLine("WebView2 Runtime is not available; the host will not install it.");
                return 5;
            }
            Task<int>? owner = owned ? Task.Run(() => input.ReadByte()) : null;
            return RunWindow(html, args is ["--render-smoke"] or ["--session-smoke"] or ["--static-smoke"] or ["--session-static-smoke"], owner, capture, visual);
        }
        catch (Exception e) when (e is IOException or InvalidOperationException or ArgumentException
                                  or InvalidDataException or UnauthorizedAccessException or System.Text.Json.JsonException
                                  or TimeoutException or OperationCanceledException or FormatException
                                  or System.Runtime.InteropServices.COMException or System.Xml.XmlException
                                  or System.Net.Sockets.SocketException or System.Security.Authentication.AuthenticationException)
        {
            Console.Error.WriteLine("Browser preview refused an invalid frame or could not initialize safely.");
            return 1;
        }
    }

    private static bool RuntimeAvailable()
    {
        try { return !string.IsNullOrEmpty(CoreWebView2Environment.GetAvailableBrowserVersionString()); }
        catch (WebView2RuntimeNotFoundException) { return false; }
    }

    private static int RunWindow(string html, bool smoke, Task<int>? owner, bool capture, bool visual)
    {
        string profile = Directory.CreateTempSubdirectory("RustOllama.WebView2.").FullName;
        uint browserPid = 0;
        Process? ownedBrowser = null;
        var startup = Stopwatch.StartNew();
        var shutdown = new Stopwatch();
        bool rendered = false, releaseProven = false, profileRemoved = false;
        int result = 1;
        PreviewSample? sample = null;
        byte[]? screenshot = null;
        try
        {
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            using var form = new Form {
                Text = visual ? "RustOllama · Artefacto estático" : "RustOllama · Vista WebView2 local",
                StartPosition = FormStartPosition.CenterScreen,
                ClientSize = new Size(800, 560),
            };
            if (smoke)
            {
                form.Opacity = 0;
                form.ShowInTaskbar = false;
            }
            using var view = new WebView2 { Dock = DockStyle.Fill, Visible = false, AllowExternalDrop = false };
            form.Controls.Add(view);
            using var watchdog = new System.Windows.Forms.Timer { Interval = 20_000 };
            using var lifetime = new System.Windows.Forms.Timer { Interval = 100 };
            bool closing = false, canExit = false, initializing = false, controllerAttempted = false;
            bool viewReleased = false, capturing = false;
            // Keep at most one owned background preview alive. The timer
            // counts time without focus, not keyboard/mouse activity elsewhere.
            var lastForeground = Stopwatch.StartNew();
            CoreWebView2Environment? liveEnvironment = null;
            uint? exitPid = null;
            bool normalExit = false;
            string stage = "environment";

            void RequestClose(int code)
            {
                if (closing)
                {
                    if (code != 0 && result == 0) result = code;
                    return;
                }
                result = code;
                closing = true;
                shutdown.Start();
                watchdog.Stop();
                lifetime.Start();
            }

            form.FormClosing += (_, e) =>
            {
                if (canExit) return;
                e.Cancel = true;
                RequestClose(rendered && (!capture || screenshot is not null) ? 0 : 1);
            };

            lifetime.Tick += (_, _) =>
            {
                if (!closing && owner?.IsCompleted == true)
                    RequestClose(owner.IsCompletedSuccessfully && owner.Result == -1 ? 0 : 1);
                if (!closing && owner is not null && rendered && !smoke && !capture)
                {
                    if (form.ContainsFocus && form.WindowState != FormWindowState.Minimized)
                        lastForeground.Restart();
                    else if (lastForeground.Elapsed >= TimeSpan.FromMinutes(2))
                        RequestClose(0);
                }
                if (!closing) return;

                if (!initializing && !capturing && !viewReleased)
                {
                    try
                    {
                        view.Dispose();
                        viewReleased = true;
                    }
                    catch (Exception e) when (e is InvalidOperationException or System.Runtime.InteropServices.COMException)
                    {
                        Console.Error.WriteLine("WebView2 controller release was not confirmed.");
                        result = 4;
                    }
                }
                // A failed or interrupted controller initialization may have
                // started a browser even when no PID was returned. Preserve
                // the profile unless the owning environment confirms exit.
                // The environment event is preferred. A Process handle opened
                // while this controller was live identifies the same kernel
                // process even if its PID is recycled or the event is delayed.
                bool handleExited = false;
                if (ownedBrowser is not null)
                {
                    try
                    {
                        handleExited = ownedBrowser.HasExited;
                        if (handleExited && exitPid != browserPid)
                            normalExit = ownedBrowser.ExitCode == 0;
                    }
                    catch (Exception e) when (e is InvalidOperationException or System.ComponentModel.Win32Exception)
                    {
                        handleExited = false;
                    }
                }
                releaseProven = viewReleased && !initializing && !capturing
                    && (!controllerAttempted || (browserPid != 0 && (exitPid == browserPid || handleExited)));
                if (releaseProven && controllerAttempted && exitPid != browserPid)
                    Console.Error.WriteLine("WebView2 owning browser exit confirmed by retained process handle.");
                if (!releaseProven && result != 4 && shutdown.ElapsedMilliseconds < 10_000) return;
                if (!releaseProven) result = 4;
                else if (controllerAttempted && !normalExit && result == 0) result = 1;
                lifetime.Stop();
                canExit = true;
                form.Close();
            };
            if (owner is not null) lifetime.Start();
            watchdog.Tick += (_, _) =>
            {
                Console.Error.WriteLine($"WebView2 timed out during {stage}.");
                RequestClose(1);
            };
            form.Shown += async (_, _) =>
            {
                if (owner?.IsCompleted == true)
                {
                    RequestClose(owner.IsCompletedSuccessfully && owner.Result == -1 ? 0 : 1);
                    return;
                }
                watchdog.Start();
                initializing = true;
                try
                {
                    var scheme = new CoreWebView2CustomSchemeRegistration(PreviewScheme) {
                        HasAuthorityComponent = true,
                        TreatAsSecure = false,
                    };
                    var envOptions = new CoreWebView2EnvironmentOptions(
                        allowSingleSignOnUsingOSPrimaryAccount: false,
                        customSchemeRegistrations: new List<CoreWebView2CustomSchemeRegistration> { scheme });
                    var env = await CoreWebView2Environment.CreateAsync(userDataFolder: profile, options: envOptions);
                    if (form.IsDisposed || closing) return;
                    if (!Path.TrimEndingDirectorySeparator(Path.GetFullPath(env.UserDataFolder))
                        .Equals(Path.TrimEndingDirectorySeparator(Path.GetFullPath(profile)), StringComparison.OrdinalIgnoreCase))
                        throw new InvalidOperationException("Effective profile root differs.");
                    liveEnvironment = env;
                    env.BrowserProcessExited += (_, e) =>
                    {
                        exitPid = checked((uint)e.BrowserProcessId);
                        normalExit = e.BrowserProcessExitKind == CoreWebView2BrowserProcessExitKind.Normal;
                        if (!closing) RequestClose(1);
                    };
                    var options = env.CreateCoreWebView2ControllerOptions();
                    options.IsInPrivateModeEnabled = true;
                    stage = "controller";
                    controllerAttempted = true;
                    await view.EnsureCoreWebView2Async(env, options);
                    if (form.IsDisposed) return;
                    var core = view.CoreWebView2 ?? throw new InvalidOperationException("Missing WebView2.");
                    browserPid = checked((uint)core.BrowserProcessId);
                    try
                    {
                        var process = Process.GetProcessById(checked((int)browserPid));
                        try
                        {
                            // Force handle acquisition now, not during shutdown.
                            _ = process.SafeHandle;
                            if (!process.HasExited && checked((uint)core.BrowserProcessId) == browserPid)
                                ownedBrowser = process;
                            else process.Dispose();
                        }
                        catch { process.Dispose(); throw; }
                    }
                    catch (Exception e) when (e is ArgumentException or InvalidOperationException or System.ComponentModel.Win32Exception)
                    {
                        // No handle fallback: retain the original event-only proof.
                        Console.Error.WriteLine("WebView2 process handle unavailable; awaiting environment exit event.");
                    }
                    if (closing) return;
                    if (!core.Profile.IsInPrivateModeEnabled)
                        throw new InvalidOperationException("InPrivate profile not granted.");

                    stage = "navigation";
                    Configure(core);
                    byte[] document = Encoding.UTF8.GetBytes(html);
                    bool pending = true;
                    bool served = false;
                    ulong? permittedId = null;
                    core.NavigationStarting += (_, e) =>
                    {
                        if (pending && e.Uri == PreviewUrl && !e.IsRedirected)
                        {
                            pending = false;
                            permittedId = e.NavigationId;
                        }
                        else e.Cancel = true;
                    };
                    core.WebResourceRequested += (_, e) =>
                    {
                        if (!served && permittedId.HasValue && e.Request.Uri == PreviewUrl
                            && e.Request.Method == "GET" && e.ResourceContext == CoreWebView2WebResourceContext.Document)
                        {
                            served = true;
                            e.Response = env.CreateWebResourceResponse(new MemoryStream(document, writable: false),
                                200, "OK", "Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: " + Frame.Policy);
                        }
                        else e.Response = env.CreateWebResourceResponse(new MemoryStream(), 403, "Blocked", "Content-Length: 0");
                    };
                    core.NavigationCompleted += async (_, e) =>
                    {
                        if (closing || permittedId != e.NavigationId) return;
                        watchdog.Stop();
                        rendered = e.IsSuccess && served && core.Source == PreviewUrl;
                        if (rendered && capture)
                        {
                            stage = "capture";
                            capturing = true;
                            watchdog.Start();
                            try
                            {
                                if (view.ClientSize.Width is < 1 or > 2048 || view.ClientSize.Height is < 1 or > 2048)
                                    throw new InvalidDataException("Capture viewport exceeds the limit.");
                                using var png = new MemoryStream();
                                await core.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png, png);
                                if (closing || form.IsDisposed) return;
                                screenshot = CaptureReceipt.Validate(png);
                                RequestClose(0);
                            }
                            catch (Exception error)
                            {
                                Console.Error.WriteLine($"WebView2 capture failed: {error.GetType().Name}.");
                                if (!form.IsDisposed) RequestClose(1);
                            }
                            finally { capturing = false; }
                        }
                        else if (rendered && smoke)
                        {
                            sample = PreviewSample.Capture(env, browserPid, startup.ElapsedMilliseconds);
                            if (owner is not null) Console.WriteLine(visual ? "READY: owned WebView2 static artifact rendered" : "READY: owned WebView2 source rendered");
                            else RequestClose(0);
                        }
                        else if (rendered)
                        {
                            lastForeground.Restart();
                            view.Visible = true;
                        }
                        else
                        {
                            Console.Error.WriteLine($"WebView2 local navigation did not complete: {e.WebErrorStatus}.");
                            RequestClose(1);
                        }
                    };
                    view.Visible = true;
                    core.Navigate(PreviewUrl);
                }
                catch (Exception error)
                {
                    // Event callbacks must not fall through to a partially
                    // configured renderer or expose native exception paths.
                    Console.Error.WriteLine($"WebView2 failed during {stage}: {error.GetType().Name}.");
                    if (!form.IsDisposed) RequestClose(1);
                }
                finally { initializing = false; }
            };
            Application.Run(form);
            GC.KeepAlive(liveEnvironment);
            if ((smoke && !rendered || capture && screenshot is null) && result == 0) result = 1;
        }
        finally
        {
            if (!releaseProven)
                Console.Error.WriteLine("WebView2 owning browser exit was not confirmed; profile retained.");
            profileRemoved = releaseProven && TidyProfile(profile);
            if (!profileRemoved)
            {
                Console.Error.WriteLine("Temporary WebView2 profile cleanup was not confirmed.");
                result = 4;
            }
            ownedBrowser?.Dispose();
            shutdown.Stop();
        }

        if (result == 0 && capture && screenshot is not null)
            Console.WriteLine(CaptureReceipt.Json(screenshot, visual));
        else if (result == 0 && smoke && sample is not null)
        {
            Console.WriteLine("METRICS: " + sample.ToJson(shutdown.ElapsedMilliseconds, profileRemoved));
            Console.WriteLine("PASS: one in-memory WebView2 navigation with restrictive settings");
        }
        else if (result == 1) Console.Error.WriteLine("The restricted WebView2 view could not be opened.");
        return result;
    }

    private static void Configure(CoreWebView2 core)
    {
        var s = core.Settings;
        s.IsScriptEnabled = false;
        s.IsWebMessageEnabled = false;
        s.AreHostObjectsAllowed = false;
        s.AreDevToolsEnabled = false;
        s.AreDefaultContextMenusEnabled = false;
        s.AreBrowserAcceleratorKeysEnabled = false;
        s.AreDefaultScriptDialogsEnabled = false;
        s.IsStatusBarEnabled = false;
        s.IsGeneralAutofillEnabled = false;
        s.IsPasswordAutosaveEnabled = false;
        core.NewWindowRequested += (_, e) => e.Handled = true;
        core.FrameNavigationStarting += (_, e) => e.Cancel = true;
        core.PermissionRequested += (_, e) => e.State = CoreWebView2PermissionState.Deny;
        core.DownloadStarting += (_, e) => { e.Cancel = true; e.Handled = true; };
        core.LaunchingExternalUriScheme += (_, e) => e.Cancel = true;
        core.AddWebResourceRequestedFilter("*", CoreWebView2WebResourceContext.All,
            CoreWebView2WebResourceRequestSourceKinds.All);

    }

    private static bool TidyProfile(string root)
    {
        for (int i = 0; i < 24; i++)
        {
            try
            {
                if (!Directory.Exists(root)) return true;
                var dir = new DirectoryInfo(root);
                if ((dir.Attributes & FileAttributes.ReparsePoint) != 0) return false;
                dir.Delete(recursive: true);
                return true;
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException) { Thread.Sleep(125); }
        }
        return !Directory.Exists(root);
    }
}
