using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

internal sealed class WorkspaceJob : IDisposable
{
    private const uint CreateSuspended = 0x4, CreateNoWindow = 0x08000000, CreateUnicodeEnvironment = 0x400;
    private const uint KillOnJobClose = 0x2000;
    private const int BasicAccounting = 1, ExtendedLimits = 9;
    private const uint WaitSignaled = 0;
    private readonly SafeFileHandle job;
    private readonly SafeFileHandle process;
    internal int Pid { get; }
    internal bool Exited => WaitForSingleObject(process, 0) == WaitSignaled;

    private WorkspaceJob(SafeFileHandle job, SafeFileHandle process, int pid) =>
        (this.job, this.process, Pid) = (job, process, pid);

    internal static WorkspaceJob Start(string exe, string root, IReadOnlyList<string> args)
    {
        SafeFileHandle job = CreateJobObjectW(IntPtr.Zero, null);
        SafeFileHandle? process = null;
        if (job.IsInvalid) { job.Dispose(); throw new IOException("Job unavailable."); }
        try
        {
            var limits = new ExtendedLimitInformation();
            limits.Basic.LimitFlags = KillOnJobClose;
            if (!SetInformationJobObject(job, ExtendedLimits, ref limits,
                (uint)Marshal.SizeOf<ExtendedLimitInformation>()))
                throw new IOException("Job shutdown policy rejected.");
            var startup = new StartupInfo { Cb = Marshal.SizeOf<StartupInfo>() };
            // lpApplicationName is exact. Arguments are Windows CRT-quoted, not shell text.
            var command = new StringBuilder(Quote(exe));
            foreach (string arg in args) command.Append(' ').Append(Quote(arg));
            var variables = new List<string>();
            foreach (string key in new[] { "DOTNET_ROOT", "DOTNET_ROOT_ARM64", "DOTNET_ROOT_X64",
                "SystemRoot", "TEMP", "TMP", "WINDIR" })
            {
                string? value = Environment.GetEnvironmentVariable(key);
                if (!string.IsNullOrEmpty(value)) variables.Add(key + "=" + value);
            }
            variables.Sort(StringComparer.OrdinalIgnoreCase);
            IntPtr environment = Marshal.StringToHGlobalUni(string.Join('\0', variables) + "\0\0");
            ProcessInformation spawned;
            try
            {
                if (!CreateProcessW(exe, command, IntPtr.Zero, IntPtr.Zero, false,
                    CreateSuspended | CreateNoWindow | CreateUnicodeEnvironment, environment, root, ref startup, out spawned))
                    throw new IOException("Reviewed server could not start.");
            }
            finally { Marshal.FreeHGlobal(environment); }
            process = new SafeFileHandle(spawned.Process, ownsHandle: true);
            using var primaryThread = new SafeFileHandle(spawned.Thread, ownsHandle: true);
            if (!AssignProcessToJobObject(job, process))
                throw new IOException("Windows did not admit the suspended server to its job.");
            if (ResumeThread(primaryThread) != 1)
                throw new IOException("The suspended server could not be resumed.");
            return new WorkspaceJob(job, process, checked((int)spawned.Pid));
        }
        catch
        {
            // Only the exact suspended/owned process handle is used, never a PID lookup.
            if (process is not null)
            {
                _ = TerminateProcess(process, 1);
                _ = WaitForSingleObject(process, 2000);
                process.Dispose();
            }
            job.Dispose();
            throw;
        }
    }

    internal bool Stop()
    {
        var clock = Stopwatch.StartNew();
        bool terminated = TerminateJobObject(job, 0);
        while (clock.ElapsedMilliseconds < 3500)
        {
            if (!QueryInformationJobObject(job, BasicAccounting, out var info,
                (uint)Marshal.SizeOf<BasicAccountingInformation>(), IntPtr.Zero))
                return false;
            if (info.ActiveProcesses == 0) return Exited;
            if (!terminated) return false;
            Thread.Sleep(25);
        }
        return false;
    }

    public void Dispose()
    {
        job.Dispose(); // KILL_ON_JOB_CLOSE fallback, including supervisor death.
        process.Dispose();
    }

    private static string Quote(string value)
    {
        var quoted = new StringBuilder("\"");
        int slashes = 0;
        foreach (char c in value)
        {
            if (c == '\\') { slashes++; continue; }
            quoted.Append('\\', c == '"' ? slashes * 2 + 1 : slashes);
            quoted.Append(c);
            slashes = 0;
        }
        quoted.Append('\\', slashes * 2);
        return quoted.Append('"').ToString();
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct StartupInfo
    {
        internal int Cb;
        internal IntPtr Reserved, Desktop, Title;
        internal uint X, Y, XSize, YSize, XCountChars, YCountChars, FillAttribute, Flags;
        internal ushort ShowWindow, Reserved2;
        internal IntPtr ReservedPointer, StdInput, StdOutput, StdError;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ProcessInformation
    {
        internal IntPtr Process, Thread;
        internal uint Pid, ThreadId;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BasicLimitInformation
    {
        internal long PerProcessUserTime, PerJobUserTime;
        internal uint LimitFlags;
        internal nuint MinWorkingSet, MaxWorkingSet;
        internal uint ActiveProcessLimit;
        internal nuint Affinity;
        internal uint PriorityClass, SchedulingClass;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IoCounters
    {
        internal ulong ReadOperations, WriteOperations, OtherOperations, ReadBytes, WriteBytes, OtherBytes;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ExtendedLimitInformation
    {
        internal BasicLimitInformation Basic;
        internal IoCounters Io;
        internal nuint ProcessMemory, JobMemory, PeakProcessMemory, PeakJobMemory;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BasicAccountingInformation
    {
        internal long TotalUser, TotalKernel, PeriodUser, PeriodKernel;
        internal uint Faults, TotalProcesses, ActiveProcesses, TerminatedProcesses;
    }

    [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern SafeFileHandle CreateJobObjectW(IntPtr attributes, string? name);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern bool SetInformationJobObject(SafeFileHandle job, int type,
        ref ExtendedLimitInformation data, uint length);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern bool QueryInformationJobObject(SafeFileHandle job, int type,
        out BasicAccountingInformation data, uint length, IntPtr returnedLength);
    [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern bool CreateProcessW(string exe, StringBuilder command, IntPtr procAttributes,
        IntPtr threadAttributes, bool inherit, uint flags, IntPtr environment, string directory,
        ref StartupInfo startup, out ProcessInformation process);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern bool AssignProcessToJobObject(SafeFileHandle job, SafeFileHandle process);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern uint ResumeThread(SafeFileHandle thread);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern bool TerminateJobObject(SafeFileHandle job, uint exitCode);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern bool TerminateProcess(SafeFileHandle process, uint exitCode);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern uint WaitForSingleObject(SafeFileHandle handle, uint timeout);
}
