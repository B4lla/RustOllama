using System.Buffers.Binary;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Text.Json;

internal static class LoopbackOwner
{
    private const int AfInet = 2, AfInet6 = 23, OwnerPidAll = 5;
    private const uint InsufficientBuffer = 122;
    private const uint Listen = 2, Established = 5;
    private const uint LoopbackV4 = 0x0100007f;
    private const int MaxTableBytes = 4 * 1024 * 1024;

    [DllImport("iphlpapi.dll", ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint GetExtendedTcpTable(
        IntPtr table, ref uint size, [MarshalAs(UnmanagedType.Bool)] bool sort,
        int addressFamily, int tableClass, uint reserved);

    private readonly record struct Row(uint State, uint Local, ushort LocalPort,
        uint Remote, ushort RemotePort, uint Pid);

    internal static int Run(string[] args)
    {
        bool review = args is ["--loopback-review", _, _];
        if (!review && (args.Length != 6 || args[0] != "--loopback-check")) return 2;
        if (!int.TryParse(args[1], NumberStyles.None, CultureInfo.InvariantCulture, out int pid)
            || pid <= 0
            || !ushort.TryParse(args[2], NumberStyles.None, CultureInfo.InvariantCulture, out ushort port)
            || port < 1024)
            return 2;

        try
        {
            using var process = Process.GetProcessById(pid);
            if (process.SafeHandle.IsInvalid || process.HasExited) return 1;
            long actual = process.StartTime.ToUniversalTime().Ticks;
            if (review)
            {
                if (!Listener((uint)pid, port) || process.HasExited) return 1;
                // This headless mode delivers only review metadata, not content.
                Console.WriteLine(JsonSerializer.Serialize(new { schema = 1, pid, port, started_utc_ticks = actual }));
                return 0;
            }
            if (!long.TryParse(args[3], NumberStyles.None, CultureInfo.InvariantCulture, out long expected)
                || expected <= 0 || expected != actual
                || !ushort.TryParse(args[5], NumberStyles.None, CultureInfo.InvariantCulture, out ushort client))
                return 1;
            bool verified = args[4] switch
            {
                "listen" when client == 0 => Listener((uint)pid, port),
                "connected" when client >= 1024 && client != port =>
                    Connection((uint)pid, port, client) && Listener((uint)pid, port),
                "alive" when client == 0 => Listener((uint)pid, port),
                _ => false,
            };
            if (!verified || process.HasExited) return 1;
            Console.WriteLine("OWNERSHIP VERIFIED");
            return 0;
        }
        catch (Exception e) when (e is ArgumentException or IOException or InvalidOperationException
            or System.ComponentModel.Win32Exception or UnauthorizedAccessException or OverflowException)
        {
            return 1;
        }
    }

    // Metadata-only discovery. Do not query ports, read process arguments or
    // attribute a shared runtime to a workspace based on its name.
    internal static int Discover(string root)
    {
        if (!Console.IsOutputRedirected) return 2;
        root = WorkspaceLaunch.Local(root, directory: true);
        var v4 = Table(AfInet).Where(r => r.State == Listen).ToArray();
        var v6 = Table(AfInet6).Where(r => r.State == Listen)
            .Select(r => r.LocalPort).ToHashSet();
        var candidates = v4.GroupBy(r => r.LocalPort)
            .Where(g => g.Key >= 1024 && g.Count() == 1 && g.First().Local == LoopbackV4 &&
                g.First().Pid > 0 && g.First().Pid <= int.MaxValue && !v6.Contains(g.Key))
            .Select(g => g.First()).OrderBy(r => r.LocalPort).ToArray();
        const int inspectionLimit = 128, resultLimit = 32;
        var rows = new List<object>();
        bool more = candidates.Length > inspectionLimit;
        foreach (var row in candidates.Take(inspectionLimit))
        {
            try
            {
                using var process = Process.GetProcessById(checked((int)row.Pid));
                if (process.SafeHandle.IsInvalid || process.HasExited) continue;
                long started = process.StartTime.ToUniversalTime().Ticks;
                string? executable = process.MainModule?.FileName;
                if (string.IsNullOrEmpty(executable)) continue;
                executable = WorkspaceLaunch.Local(executable, directory: false);
                string relative = Path.GetRelativePath(root, executable).Replace('\\', '/');
                if (!Frame.SafePath(relative) || Path.IsPathRooted(relative) ||
                    relative.StartsWith("../", StringComparison.Ordinal)) continue;
                if (!Listener(row.Pid, row.LocalPort) || process.HasExited) continue;
                if (rows.Count == resultLimit) { more = true; break; }
                rows.Add(new { pid = row.Pid, port = row.LocalPort,
                    started_utc_ticks = started, executable = relative });
            }
            catch (Exception e) when (e is ArgumentException or IOException or InvalidOperationException
                or System.ComponentModel.Win32Exception or UnauthorizedAccessException or NotSupportedException)
            {
                // Inaccessible or exited processes are not eligible.
            }
        }
        Console.WriteLine(JsonSerializer.Serialize(new { schema = 1, type = "workspace_listener_candidates",
            attribution = "executable_within_root", network_authorized = false,
            candidates = rows, more }));
        return 0;
    }

    internal static bool PortListening(ushort port) =>
        Table(AfInet).Concat(Table(AfInet6)).Any(r => r.LocalPort == port && r.State == Listen);

    internal static uint? ListenerPid(ushort port)
    {
        var ipv4 = Table(AfInet).Where(r => r.LocalPort == port && r.State == Listen).ToArray();
        if (ipv4.Length != 1 || ipv4[0].Local != LoopbackV4 || ipv4[0].Pid == 0
            || ipv4[0].Pid > int.MaxValue || Table(AfInet6).Any(r => r.LocalPort == port && r.State == Listen))
            return null;
        return ipv4[0].Pid;
    }

    internal static bool Listener(uint pid, ushort port)
    {
        return ListenerPid(port) == pid;
    }

    private static bool Connection(uint pid, ushort port, ushort client)
    {
        var matches = Table(AfInet)
            .Where(r => r.LocalPort == port && r.RemotePort == client &&
                r.Local == LoopbackV4 && r.Remote == LoopbackV4)
            .ToArray();
        return matches.Length == 1 && matches[0].Pid == pid && matches[0].State == Established;
    }

    private static List<Row> Table(int family)
    {
        uint needed = 0;
        uint result = GetExtendedTcpTable(IntPtr.Zero, ref needed, false, family, OwnerPidAll, 0);
        if (result != InsufficientBuffer) throw new IOException("No TCP ownership table.");
        for (int attempt = 0; attempt < 3; attempt++)
        {
            if (needed < sizeof(uint) || needed > MaxTableBytes)
                throw new IOException("TCP ownership table size rejected.");
            uint allocated = needed;
            IntPtr buffer = Marshal.AllocHGlobal(checked((int)allocated));
            try
            {
                result = GetExtendedTcpTable(buffer, ref needed, false, family, OwnerPidAll, 0);
                if (result == InsufficientBuffer) continue;
                if (result != 0 || needed > allocated)
                    throw new IOException("TCP ownership table unavailable.");
                return ReadRows(buffer, needed, family);
            }
            finally { Marshal.FreeHGlobal(buffer); }
        }
        throw new IOException("TCP ownership table was unstable.");
    }

    private static List<Row> ReadRows(IntPtr data, uint allocated, int family)
    {
        // MIB_TCPROW_OWNER_PID (six DWORDs) and MIB_TCP6ROW_OWNER_PID
        // (two IPv6 addresses with scope IDs and DWORD ports/state/PID).
        int width = family == AfInet ? 24 : 56;
        uint count = unchecked((uint)Marshal.ReadInt32(data));
        if (allocated < sizeof(uint) || count > (allocated - sizeof(uint)) / (uint)width)
            throw new IOException("Invalid TCP ownership row count.");
        var rows = new List<Row>(checked((int)count));
        for (int i = 0; i < count; i++)
        {
            int offset = sizeof(uint) + i * width;
            uint Read(int column) => unchecked((uint)Marshal.ReadInt32(data, offset + column));
            ushort Port(int column) => BinaryPrimitives.ReverseEndianness(unchecked((ushort)Read(column)));
            rows.Add(family == AfInet
                ? new Row(Read(0), Read(4), Port(8), Read(12), Port(16), Read(20))
                : new Row(Read(48), 0, Port(20), 0, Port(44), Read(52)));
        }
        return rows;
    }
}
