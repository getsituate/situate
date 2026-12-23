$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true

# Elevated runners can create files owned by Administrators instead of the test user.
# Set the default owner for this process and its children, not the machine policy.
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
if ($identity.Owner -ne $identity.User) {
    Write-Host 'Using the test account instead of the default group owner for new files.'
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security.Principal;

public static class TestFileOwner {
    [DllImport("advapi32.dll", SetLastError = true)]
    static extern bool SetTokenInformation(IntPtr token, int kind, ref IntPtr owner, int size);

    public static void UseCurrentUser() {
        using (var identity = WindowsIdentity.GetCurrent(TokenAccessLevels.Query | TokenAccessLevels.AdjustDefault)) {
            var sid = new byte[identity.User.BinaryLength];
            identity.User.GetBinaryForm(sid, 0);
            var pinned = GCHandle.Alloc(sid, GCHandleType.Pinned);
            try {
                var owner = pinned.AddrOfPinnedObject();
                const int TokenOwner = 4;
                if (!SetTokenInformation(identity.Token, TokenOwner, ref owner, IntPtr.Size))
                    throw new Win32Exception();
            } finally {
                pinned.Free();
            }
        }
    }
}
'@
    [TestFileOwner]::UseCurrentUser()
}

$root = Join-Path $env:USERPROFILE ([IO.Path]::GetRandomFileName())
New-Item -ItemType Directory -Path $root | Out-Null
try {
    $acl = Get-Acl -LiteralPath $root
    $acl.SetSecurityDescriptorSddlForm("D:P(A;OICI;FA;;;$($identity.User.Value))(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", [Security.AccessControl.AccessControlSections]::Access)
    Set-Acl -LiteralPath $root -AclObject $acl
    $env:TMP = $env:TEMP = $root
    $probe = New-Item -ItemType File -Path (Join-Path $root 'owner-check')
    if ((Get-Acl -LiteralPath $probe.FullName).GetOwner([Security.Principal.SecurityIdentifier]) -ne $identity.User) {
        throw 'Windows test files must belong to the test account.'
    }
    rustup @args
    if ($LASTEXITCODE -ne 0) { throw "Windows Cargo tests failed ($LASTEXITCODE)." }
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
