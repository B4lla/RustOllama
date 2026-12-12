using System.Diagnostics;
using System.Text.Json;
using Microsoft.Web.WebView2.Core;

internal sealed record PreviewSample(
    long ReadyMs, long? HostPrivateBytes, long? HostCpuMs,
    int? RuntimeReported, int? RuntimeMeasured, bool? BrowserObserved,
    long? RuntimePrivateBytes, long? RuntimeCpuMs)
{
    internal static PreviewSample Capture(CoreWebView2Environment environment, uint browserPid, long readyMs)
    {
        using var host = Process.GetCurrentProcess();
        var now = DateTime.UtcNow;
        var hostMetrics = Read(host, DateTime.MinValue, now);
        try
        {
            var processes = environment.GetProcessInfos();
            if (processes.Count is < 1 or > 64 || processes.Select(p => p.ProcessId).Distinct().Count() != processes.Count)
                return Unknown(readyMs, hostMetrics);
            DateTime hostStarted = host.StartTime.ToUniversalTime();
            long memory = 0, cpu = 0;
            int measured = 0;
            bool browserObserved = false;
            foreach (var entry in processes)
            {
                browserObserved |= entry.ProcessId == browserPid && entry.Kind == CoreWebView2ProcessKind.Browser;
                try
                {
                    using var process = Process.GetProcessById(checked((int)entry.ProcessId));
                    if (Read(process, hostStarted, now) is { } observed)
                    {
                        memory += observed.Memory;
                        cpu += observed.Cpu;
                        measured++;
                    }
                }
                catch (Exception e) when (e is ArgumentException or OverflowException) { }
            }
            // Never report an incomplete sum as the total for this snapshot.
            return new(readyMs, hostMetrics?.Memory, hostMetrics?.Cpu,
                processes.Count, measured, browserObserved,
                measured == processes.Count ? memory : null, measured == processes.Count ? cpu : null);
        }
        catch (Exception e) when (e is InvalidOperationException or System.ComponentModel.Win32Exception
            or System.Runtime.InteropServices.COMException or NotSupportedException)
        {
            return Unknown(readyMs, hostMetrics);
        }
    }

    private static PreviewSample Unknown(long readyMs, (long Memory, long Cpu)? host) =>
        new(readyMs, host?.Memory, host?.Cpu, null, null, null, null, null);

    private static (long Memory, long Cpu)? Read(Process process, DateTime earliest, DateTime latest)
    {
        try
        {
            // Anchor the handle while reading identity and metrics; a process
            // that has already exited, or is new after the snapshot, is unknown.
            if (process.SafeHandle.IsInvalid || process.HasExited) return null;
            DateTime started = process.StartTime.ToUniversalTime();
            if (started < earliest || started > latest) return null;
            long memory = process.PrivateMemorySize64;
            long cpu = (long)process.TotalProcessorTime.TotalMilliseconds;
            return memory > 0 && cpu >= 0 ? (memory, cpu) : null;
        }
        catch (Exception e) when (e is InvalidOperationException or System.ComponentModel.Win32Exception
            or NotSupportedException) { return null; }
    }

    internal string ToJson(long closeMs, bool profileRemoved) => JsonSerializer.Serialize(new
    {
        schema = 1,
        ready_ms = ReadyMs,
        close_ms = closeMs,
        host_private_bytes = HostPrivateBytes,
        host_cpu_ms = HostCpuMs,
        runtime_reported = RuntimeReported,
        runtime_measured = RuntimeMeasured,
        browser_observed = BrowserObserved,
        runtime_private_bytes = RuntimePrivateBytes,
        runtime_cpu_ms = RuntimeCpuMs,
        runtime_exit_confirmed = true,
        profile_removed = profileRemoved,
    });
}
