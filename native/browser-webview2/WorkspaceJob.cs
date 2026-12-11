using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32.SafeHandles;

internal sealed class WorkspaceJob : IDisposable
{
    private const uint CreateSuspended = 0x4, CreateNoWindow = 0x08000000, CreateUnicodeEnvironment = 0x400;
    private const uint ExtendedStartupInfoPresent = 0x80000;
    private const int ProcThreadAttributeJobList = 0x0002000d;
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
            using var attributes = new JobAttributes(job);
            var startup = new StartupInfoEx {
                Startup = new StartupInfo { Cb = Marshal.SizeOf<StartupInfoEx>() },
                Attributes = attributes.List,
            };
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
                    CreateSuspended | CreateNoWindow | CreateUnicodeEnvironment | ExtendedStartupInfoPresent,
                    environment, root, ref startup, out spawned))
                    throw new IOException("Reviewed server could not start.");
            }
            finally { Marshal.FreeHGlobal(environment); }
            process = new SafeFileHandle(spawned.Process, ownsHandle: true);
            using var primaryThread = new SafeFileHandle(spawned.Thread, ownsHandle: true);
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

    // Membership is checked using a retained process handle, not a parent PID
    // heuristic or runtime executable name. Descendants must remain in this job.
    internal bool Contains(Process candidate)
    {
        if (candidate.HasExited || candidate.SafeHandle.IsInvalid) return false;
        if (!IsProcessInJob(candidate.SafeHandle, job, out bool member))
            return false;
        return member && !candidate.HasExited;
    }

    internal bool Stop()
    {
        var clock = Stopwatch.StartNew();
        bool terminated = TerminateJobObject(job, 0);
        int terminateError = terminated ? 0 : Marshal.GetLastPInvokeError();
        while (clock.ElapsedMilliseconds < 3500)
        {
            if (!QueryInformationJobObject(job, BasicAccounting, out var info,
                (uint)Marshal.SizeOf<BasicAccountingInformation>(), IntPtr.Zero))
            {
                Console.Error.WriteLine($"Workspace job accounting failed ({Marshal.GetLastPInvokeError()}).");
                return false;
            }
            // Job accounting can reach zero before the process handle is
            // signaled. Both observations are required; neither is a proxy.
            if (info.ActiveProcesses == 0 &&
                WaitForSingleObject(process, 50) == WaitSignaled)
                return true;
            if (!terminated && info.ActiveProcesses != 0)
            {
                Console.Error.WriteLine($"Workspace job termination failed ({terminateError}).");
                return false;
            }
            Thread.Sleep(25);
        }
        Console.Error.WriteLine("Workspace job or process handle did not settle before the deadline.");
        return false;
    }

    public void Dispose()
    {
        job.Dispose(); // KILL_ON_JOB_CLOSE fallback, including supervisor death.
        process.Dispose();
    }

    private sealed class JobAttributes : IDisposable
    {
        internal IntPtr List { get; private set; }
        private IntPtr values;
        private bool initialized;

        internal JobAttributes(SafeFileHandle job)
        {
            nuint bytes = 0;
            _ = InitializeProcThreadAttributeList(IntPtr.Zero, 1, 0, ref bytes);
            if (bytes is 0 or > 65536) throw new IOException("Process attribute size rejected.");
            try
            {
                List = Marshal.AllocHGlobal(checked((int)bytes));
                values = Marshal.AllocHGlobal(IntPtr.Size);
                if (!InitializeProcThreadAttributeList(List, 1, 0, ref bytes))
                    throw new IOException("Could not initialize process attributes.");
                initialized = true;
                // The caller owns job and keeps it alive past CreateProcessW.
                Marshal.WriteIntPtr(values, job.DangerousGetHandle());
                if (!UpdateProcThreadAttribute(List, 0, (nuint)ProcThreadAttributeJobList,
                    values, (nuint)IntPtr.Size, IntPtr.Zero, IntPtr.Zero))
                    throw new IOException("Windows did not accept atomic job assignment.");
            }
            catch { Dispose(); throw; }
        }

        public void Dispose()
        {
            if (initialized) DeleteProcThreadAttributeList(List);
            if (List != IntPtr.Zero) Marshal.FreeHGlobal(List);
            if (values != IntPtr.Zero) Marshal.FreeHGlobal(values);
            initialized = false;
            List = values = IntPtr.Zero;
        }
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
    private struct StartupInfoEx
    {
        internal StartupInfo Startup;
        internal IntPtr Attributes;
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
    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern bool QueryInformationJobObject(SafeFileHandle job, int type,
        out BasicAccountingInformation data, uint length, IntPtr returnedLength);
    [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    private static extern bool CreateProcessW(string exe, StringBuilder command, IntPtr procAttributes,
        IntPtr threadAttributes, bool inherit, uint flags, IntPtr environment, string directory,
        ref StartupInfoEx startup, out ProcessInformation process);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern bool InitializeProcThreadAttributeList(IntPtr list, int count,
        uint flags, ref nuint size);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern bool UpdateProcThreadAttribute(IntPtr list, uint flags, nuint attribute,
        IntPtr value, nuint size, IntPtr previous, IntPtr returnedLength);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern uint ResumeThread(SafeFileHandle thread);
    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern bool TerminateJobObject(SafeFileHandle job, uint exitCode);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern bool TerminateProcess(SafeFileHandle process, uint exitCode);
    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    private static extern bool IsProcessInJob(SafeProcessHandle process, SafeFileHandle job,
        [MarshalAs(UnmanagedType.Bool)] out bool result);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    private static extern uint WaitForSingleObject(SafeFileHandle handle, uint timeout);
}
