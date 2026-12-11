using System.Diagnostics;
using System.Security.Cryptography;
using System.Text.Json;

internal static class WorkspaceLaunch
{
    private sealed record Review(string Root, string Executable, string ExecutableSha, string[] Args,
        ushort Port, string Route, string SourceSha);
    private static readonly TimeSpan Startup = TimeSpan.FromSeconds(12);
    private static readonly TimeSpan Session = TimeSpan.FromMinutes(10);

    internal static int Run(string spec, string sha)
    {
        if (!Console.IsInputRedirected || !Console.IsOutputRedirected) return 2;
        var review = Load(spec, sha);
        // No port discovery, adoption of an existing listener or wildcard fallback.
        if (LoopbackOwner.PortListening(review.Port))
            throw new InvalidDataException("Reviewed preview port is already in use.");
        using var lifetime = Console.OpenStandardInput();
        Task<int> owner = Task.Run(() => lifetime.ReadByte());
        if (owner.IsCompleted) return 1;

        var watch = Stopwatch.StartNew();
        WorkspaceJob job;
        // Hold the checked EXE open without write/delete sharing until spawn.
        using (var executable = Open(review.Executable, 256 * 1024 * 1024))
        {
            if (!Match(SHA256.HashData(executable), review.ExecutableSha))
                throw new InvalidDataException("Server executable digest mismatch.");
            job = WorkspaceJob.Start(review.Executable, review.Root, review.Args);
        }
        using (job)
        {
            int result = 1;
            try
            {
                while (watch.Elapsed < Startup && !owner.IsCompleted)
                {
                    using var server = FindOwnedListener(job, review.Port);
                    if (server is not null)
                    {
                        long started = server.StartTime.ToUniversalTime().Ticks;
                        Console.WriteLine(JsonSerializer.Serialize(new
                        {
                            schema = 1,
                            type = "workspace_loopback",
                            pid = server.Id,
                            started_utc_ticks = started,
                            port = review.Port,
                            route = review.Route,
                            sha256 = review.SourceSha,
                        }));
                        Console.Out.Flush();
                        while (watch.Elapsed < Session && !owner.IsCompleted)
                        {
                            if (!job.Contains(server) || !LoopbackOwner.Listener((uint)server.Id, review.Port))
                                break;
                            Thread.Sleep(100);
                        }
                        result = owner.IsCompletedSuccessfully && owner.Result == -1 ? 0 : 1;
                        break;
                    }
                    Thread.Sleep(50);
                }
            }
            catch (Exception e) when (e is IOException or ArgumentException or InvalidOperationException
                or System.ComponentModel.Win32Exception or UnauthorizedAccessException)
            {
                result = 1;
            }
            finally
            {
                if (!job.Stop()) result = 4;
            }

            if (result == 0) Console.WriteLine("WORKSPACE SERVER CLOSED");
            else Console.Error.WriteLine(result == 4 ? "Workspace job cleanup not confirmed." : "Workspace preview ended before its lease was closed.");
            return result;
        }
    }

    private static Process? FindOwnedListener(WorkspaceJob job, ushort port)
    {
        var pid = LoopbackOwner.ListenerPid(port);
        if (!pid.HasValue) return null;
        Process? candidate = null;
        try
        {
            candidate = Process.GetProcessById(checked((int)pid.Value));
            if (!job.Contains(candidate) || !LoopbackOwner.Listener(pid.Value, port)
                || candidate.HasExited)
                return null;
            // Keep the handle alive for the lifetime of the registration.
            var result = candidate;
            candidate = null;
            return result;
        }
        catch (Exception e) when (e is ArgumentException or InvalidOperationException
            or System.ComponentModel.Win32Exception or UnauthorizedAccessException)
        {
            return null;
        }
        finally { candidate?.Dispose(); }
    }

    private static Review Load(string path, string expected)
    {
        RequireSha(expected);
        using var file = Open(Local(path, directory: false), 16384);
        using var bytes = new MemoryStream();
        file.CopyTo(bytes);
        if (!Match(SHA256.HashData(bytes.GetBuffer().AsSpan(0, checked((int)bytes.Length))), expected))
            throw new InvalidDataException("Workspace review digest mismatch.");
        bytes.Position = 0;
        using var doc = JsonDocument.Parse(bytes, new JsonDocumentOptions { MaxDepth = 4 });
        var root = doc.RootElement;
        var fields = new HashSet<string>(StringComparer.Ordinal)
        {
            "schema", "root", "executable", "executable_sha256", "args", "port", "route", "source_sha256",
        };
        if (root.ValueKind != JsonValueKind.Object)
            throw new InvalidDataException("Expected a workspace review object.");
        foreach (var member in root.EnumerateObject())
            if (!fields.Remove(member.Name)) throw new InvalidDataException("Unknown or duplicate review property.");
        if (fields.Count != 0 || root.GetProperty("schema").GetInt32() != 1)
            throw new InvalidDataException("Unsupported workspace review.");
        string working = Local(Text(root, "root"), directory: true);
        string executable = Local(Text(root, "executable"), directory: false);
        if (!Path.GetExtension(executable).Equals(".exe", StringComparison.OrdinalIgnoreCase)
            || new[] { "cmd", "powershell", "pwsh", "wscript", "cscript", "mshta", "rundll32" }
                .Contains(Path.GetFileNameWithoutExtension(executable), StringComparer.OrdinalIgnoreCase))
            throw new InvalidDataException("Review a direct server executable, not a shell or script host.");
        string executableSha = Text(root, "executable_sha256");
        string sourceSha = Text(root, "source_sha256");
        RequireSha(executableSha);
        RequireSha(sourceSha);
        int port = root.GetProperty("port").GetInt32();
        string route = Text(root, "route");
        if (port is < 1024 or > 65535 || !Frame.SafePath(route))
            throw new InvalidDataException("Invalid reviewed loopback route.");
        var array = root.GetProperty("args");
        if (array.ValueKind != JsonValueKind.Array || array.GetArrayLength() > 32)
            throw new InvalidDataException("Server arguments exceed the allowed count.");
        var args = array.EnumerateArray().Select(x => x.GetString() ??
            throw new InvalidDataException("Expected a server argument string.")).ToArray();
        if (args.Sum(a => a.Length) > 4096 || args.Any(a => a.Length > 1024 || a.Any(char.IsControl)))
            throw new InvalidDataException("Server arguments exceed the allowed format.");
        return new Review(working, executable, executableSha, args, (ushort)port, route, sourceSha);
    }

    private static string Text(JsonElement root, string field) =>
        root.GetProperty(field).GetString() ?? throw new InvalidDataException("A review field was not a string.");

    private static bool Match(byte[] actual, string expected) => actual.AsSpan().SequenceEqual(Convert.FromHexString(expected));

    private static void RequireSha(string sha)
    {
        if (sha.Length != 64 || sha.Any(c => c is not (>= '0' and <= '9' or >= 'a' and <= 'f')) ||
            sha.All(c => c == '0'))
            throw new InvalidDataException("A lowercase SHA-256 is required.");
    }

    internal static string Local(string raw, bool directory)
    {
        if (raw.Length is < 4 or > 1024 || !char.IsAsciiLetter(raw[0]) || raw[1] != ':' ||
            raw[2] is not ('\\' or '/') || raw[3..].Contains(':') ||
            raw.Split(new[] { '\\', '/' }).Any(p => p == "..") || raw.Any(char.IsControl))
            throw new InvalidDataException("An ordinary absolute local path is required.");
        string full = Path.GetFullPath(raw);
        if (new DriveInfo(Path.GetPathRoot(full)!).DriveType != DriveType.Fixed)
            throw new InvalidDataException("Preview paths must be on a fixed local drive.");
        for (string? part = full; part is not null; part = Path.GetDirectoryName(part))
            if ((File.GetAttributes(part) & FileAttributes.ReparsePoint) != 0)
                throw new InvalidDataException("Preview paths cannot cross a reparse point.");
        if (directory ? !Directory.Exists(full) : !File.Exists(full))
            throw new InvalidDataException("Preview path type rejected.");
        return full;
    }

    private static FileStream Open(string path, int max)
    {
        var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
        if (file.Length is > 0 && file.Length <= max) return file;
        file.Dispose();
        throw new InvalidDataException("Reviewed file exceeded the size limit.");
    }
}
