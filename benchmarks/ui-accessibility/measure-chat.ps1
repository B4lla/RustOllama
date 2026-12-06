param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$Fixture,
    [Parameter(Mandatory)][ValidateSet('GPUI', 'Floem')][string]$Candidate
)

$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Runtime.InteropServices;

public static class ChatProbeKeyboard {
    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool PostMessage(IntPtr window, uint message, UIntPtr key, IntPtr flags);

    [DllImport("user32.dll")]
    private static extern uint MapVirtualKey(uint key, uint mapType);

    public static bool PageKey(IntPtr window, uint key) {
        int flags = 0x01000001 | ((int)(MapVirtualKey(key, 0) & 0xFF) << 16);
        return PostMessage(window, 0x0100, new UIntPtr(key), new IntPtr(flags))
            && PostMessage(window, 0x0101, new UIntPtr(key), new IntPtr(flags | unchecked((int)0xC0000000)));
    }
}
'@

$fixturePath = (Resolve-Path -LiteralPath $Fixture).ProviderPath
$probe = Start-Process -FilePath $Executable -ArgumentList @('--chat', ('"' + $fixturePath + '"')) -PassThru

function Wait-Page([string]$Range) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $title = "F00a $Candidate | Messages $Range"
    do {
        $probe.Refresh()
        if ($probe.HasExited) { throw "Probe exited with $($probe.ExitCode)" }
        if ($probe.MainWindowHandle -ne 0 -and $probe.MainWindowTitle -eq $title) { return }
        Start-Sleep -Milliseconds 50
    } while ($clock.Elapsed.TotalSeconds -lt 12)
    throw "Expected $title, observed $($probe.MainWindowTitle)"
}

try {
    Wait-Page '1-100'
    if (![ChatProbeKeyboard]::PageKey($probe.MainWindowHandle, 0x22)) {
        throw 'Failed to send PageDown to the probe window'
    }
    Wait-Page '101-200'
    if (![ChatProbeKeyboard]::PageKey($probe.MainWindowHandle, 0x21)) {
        throw 'Failed to send PageUp to the probe window'
    }
    Wait-Page '1-100'
    [ordered]@{
        candidate = $Candidate
        observed_pages = @('1-100', '101-200', '1-100')
    } | ConvertTo-Json -Compress
} finally {
    if (!$probe.HasExited) {
        $null = $probe.CloseMainWindow()
        if (!$probe.WaitForExit(3000)) { $probe.Kill(); $null = $probe.WaitForExit(3000) }
    }
    $probe.Dispose()
}
