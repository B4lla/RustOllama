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
            if (args is ["--runtime-available"])
            {
                return RuntimeAvailable() ? 0 : 5;
            }
            bool owned = args is ["--session-preview"] or ["--session-smoke"];
            if (!owned && args is not [] && args is not ["--verify-frame"] && args is not ["--render-smoke"])
                return 2;
            if (!Console.IsInputRedirected)
                throw new InvalidDataException("Supply a reviewed frame through stdin.");
            using Stream input = Console.OpenStandardInput();
            var frame = (owned ? Frame.ReadSessionAsync(input) : Frame.ReadAsync(input))
                .WaitAsync(TimeSpan.FromSeconds(11)).GetAwaiter().GetResult();
            string html = frame.Html();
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
            return RunWindow(html, args is ["--render-smoke"] or ["--session-smoke"], owner);
        }
        catch (Exception e) when (e is IOException or InvalidOperationException or ArgumentException
                                  or InvalidDataException or UnauthorizedAccessException or System.Text.Json.JsonException
                                  or TimeoutException or OperationCanceledException or FormatException
                                  or System.Runtime.InteropServices.COMException)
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

    private static int RunWindow(string html, bool smoke, Task<int>? owner)
    {
        string profile = Directory.CreateTempSubdirectory("RustOllama.WebView2.").FullName;
        int browserPid = 0;
        bool rendered = false;
        int result = 1;
        try
        {
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            using var form = new Form {
                Text = "RustOllama · Vista WebView2 local",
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
            using var ownership = new System.Windows.Forms.Timer { Interval = 100 };
            if (owner is not null)
            {
                ownership.Tick += (_, _) =>
                {
                    if (!owner.IsCompleted) return;
                    ownership.Stop();
                    // This pipe is a lifetime signal only, never a command channel.
                    result = owner.IsCompletedSuccessfully && owner.Result == -1 ? 0 : 1;
                    form.Close();
                };
                ownership.Start();
            }
            string stage = "environment";
            watchdog.Tick += (_, _) =>
            {
                watchdog.Stop();
                Console.Error.WriteLine($"WebView2 timed out during {stage}.");
                form.Close();
            };
            form.Shown += async (_, _) =>
            {
                if (owner?.IsCompleted == true)
                {
                    result = owner.IsCompletedSuccessfully && owner.Result == -1 ? 0 : 1;
                    form.Close();
                    return;
                }
                watchdog.Start();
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
                    if (form.IsDisposed) return;
                    if (!Path.TrimEndingDirectorySeparator(Path.GetFullPath(env.UserDataFolder))
                        .Equals(Path.TrimEndingDirectorySeparator(Path.GetFullPath(profile)), StringComparison.OrdinalIgnoreCase))
                        throw new InvalidOperationException("Effective profile root differs.");
                    var options = env.CreateCoreWebView2ControllerOptions();
                    options.IsInPrivateModeEnabled = true;
                    stage = "controller";
                    await view.EnsureCoreWebView2Async(env, options);
                    if (form.IsDisposed) return;
                    var core = view.CoreWebView2 ?? throw new InvalidOperationException("Missing WebView2.");
                    browserPid = checked((int)core.BrowserProcessId);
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
                    core.NavigationCompleted += (_, e) =>
                    {
                        if (permittedId != e.NavigationId) return;
                        watchdog.Stop();
                        rendered = e.IsSuccess && served && core.Source == PreviewUrl;
                        if (rendered && smoke && owner is not null)
                            Console.WriteLine("READY: owned WebView2 source rendered");
                        if (rendered && !smoke)
                        {
                            view.Visible = true;
                            result = 0;
                        }
                        else if (!(smoke && rendered && owner is not null))
                        {
                            if (!rendered) Console.Error.WriteLine($"WebView2 local navigation did not complete: {e.WebErrorStatus}.");
                            form.Close();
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
                    if (!form.IsDisposed) form.Close();
                }
            };
            Application.Run(form);
            if (smoke && owner is null && rendered) result = 0;
            if (smoke && !rendered) result = 1;
        }
        finally
        {
            if (!TidyProfile(profile, browserPid))
            {
                Console.Error.WriteLine("Temporary WebView2 profile cleanup was not confirmed.");
                result = 4;
            }
        }

        if (result == 0 && smoke) Console.WriteLine("PASS: one in-memory WebView2 navigation with restrictive settings");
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

    private static bool TidyProfile(string root, int pid)
    {
        if (pid > 0)
        {
            try
            {
                using var process = Process.GetProcessById(pid);
                _ = process.WaitForExit(1800);
            }
            catch (Exception e) when (e is ArgumentException or InvalidOperationException
                or System.ComponentModel.Win32Exception) { }
        }
        for (int i = 0; i < 8; i++)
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
