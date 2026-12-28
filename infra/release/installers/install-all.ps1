# Dial installer: irm https://dial.rootatlas.dev/install | iex (also served as /install.ps1)
# Installs the signed dial CLI and Dial Desktop on Windows.
#
# Environment variables:
#   $env:DIAL_CLI_ONLY = '1'         Install only the dial CLI (skip Dial Desktop)
#   $env:DIAL_DESKTOP_ONLY = '1'     Install only Dial Desktop (skip the dial CLI)
#   $env:DIAL_INSTALL_DESKTOP = '0'  Skip Dial Desktop installation
#   $env:DIAL_INSTALL_DESKTOP = '1'  Force Dial Desktop installation
#   $env:DIAL_VERSION = 'v0.4.1'     Pin a specific dial CLI release tag
#   $env:DIAL_DESKTOP_VERSION = 'desktop-v0.4.4'  Pin a specific Dial Desktop release tag
#   $env:DIAL_ALLOW_UNSIGNED_INSTALL = '1'  Skip the Authenticode check of the Dial Desktop
#                                    installer (its release signature is still verified)
#
# The whole installer runs in a child scope. Under `irm | iex` the script text runs in the
# caller's session, where a plain `$ErrorActionPreference = 'Stop'` (and every helper below)
# would stay behind after the install.
& {
  $ErrorActionPreference = 'Stop'
  try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
  } catch {
    # PowerShell 7+ manages TLS automatically and may omit ServicePointManager protocols.
  }

  # Tauri updater minisign public key from apps/desktop/src-tauri/tauri.release.conf.json.
  # (the same key public/install.sh checks against).
  $defaultDesktopPubkey = 'dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDlBRERBOEM2MkQ5MThDQUYKUldTdmpKRXR4cWpkbW9PUnBZQ3lrM2xjajJrQTZjWlJEcGJpM0pPTklyRmhlR1BXSUpiQlZGemMK'
  # Keep in sync with AZURE_SIGNING_PUBLISHER in the monorepo's windows-signing environment.
  # Pin the publisher name, not a certificate thumbprint: Artifact Signing rotates certificates.
  $desktopPublisher = 'Evan Pung.'

  # Minisign verifier for the signatures in Dial Desktop's latest.json, compiled once per
  # session: Ed25519 (RFC 8032, the verifier dial's CLI install.ps1 uses) over the download's
  # BLAKE2b-512 digest (RFC 7693), plus the signed trusted comment. Windows has neither
  # primitive built in. Bump the type name when this source changes.
  $minisignSource = @'
using System;
using System.IO;
using System.Numerics;
using System.Security.Cryptography;
using System.Text;

public static class DialDesktopMinisignV1
{
    private static readonly BigInteger P = BigInteger.Pow(2, 255) - 19;
    private static readonly BigInteger L = BigInteger.Pow(2, 252) + BigInteger.Parse("27742317777372353535851937790883648493");
    private static readonly BigInteger D = FieldMod(-121665 * Inverse(121666));
    private static readonly BigInteger SqrtM1 = BigInteger.ModPow(2, (P - 1) / 4, P);
    private static readonly Point Base = DecodePoint(BaseEncoding());

    private static readonly ulong[] Blake2bIv = {
        0x6a09e667f3bcc908UL, 0xbb67ae8584caa73bUL, 0x3c6ef372fe94f82bUL, 0xa54ff53a5f1d36f1UL,
        0x510e527fade682d1UL, 0x9b05688c2b3e6c1fUL, 0x1f83d9abfb41bd6bUL, 0x5be0cd19137e2179UL
    };

    private static readonly byte[] Blake2bSigma = {
         0,  1,  2,  3,  4,  5,  6,  7,  8,  9, 10, 11, 12, 13, 14, 15,
        14, 10,  4,  8,  9, 15, 13,  6,  1, 12,  0,  2, 11,  7,  5,  3,
        11,  8, 12,  0,  5,  2, 15, 13, 10, 14,  3,  6,  7,  1,  9,  4,
         7,  9,  3,  1, 13, 12, 11, 14,  2,  6,  5, 10,  4,  0, 15,  8,
         9,  0,  5,  7,  2,  4, 10, 15, 14,  1, 11, 12,  6,  8,  3, 13,
         2, 12,  6, 10,  0, 11,  8,  3,  4, 13,  7,  5, 15, 14,  1,  9,
        12,  5,  1, 15, 14, 13,  4, 10,  0,  7,  6,  3,  9,  2,  8, 11,
        13, 11,  7, 14, 12,  1,  3,  9,  5,  0, 15,  4,  8,  6,  2, 10,
         6, 15, 14,  9, 11,  3,  0,  8, 12,  2, 13,  7,  1,  4, 10,  5,
        10,  2,  8,  4,  7,  6,  1,  5, 15, 11,  9, 14,  3, 12, 13,  0
    };

    private sealed class Point
    {
        public readonly BigInteger X;
        public readonly BigInteger Y;
        public readonly BigInteger Z;
        public readonly BigInteger T;

        public Point(BigInteger x, BigInteger y, BigInteger z, BigInteger t)
        {
            X = x;
            Y = y;
            Z = z;
            T = t;
        }
    }

    // Null when the signature verifies; otherwise what is wrong with it.
    // `signatureBase64` and `publicKeyBase64` are base64 of minisign's text files,
    // as Tauri writes them to latest.json and tauri.conf.json.
    public static string Check(string payloadPath, string signatureBase64, string publicKeyBase64)
    {
        string[] keyLines = Lines(publicKeyBase64);
        string[] sigLines = Lines(signatureBase64);
        if (keyLines == null || keyLines.Length < 2) return "malformed public key";
        if (sigLines == null || sigLines.Length < 4) return "malformed signature";

        byte[] keyRaw = Decode(keyLines[1]);
        byte[] sigRaw = Decode(sigLines[1]);
        byte[] globalSignature = Decode(sigLines[3]);
        if (keyRaw == null || keyRaw.Length != 42) return "invalid public key length";
        if (sigRaw == null || sigRaw.Length != 74) return "invalid signature length";
        if (globalSignature == null || globalSignature.Length != 64) return "invalid trusted comment signature length";
        for (int i = 2; i < 10; i++)
        {
            if (keyRaw[i] != sigRaw[i]) return "the signature was made with a different key";
        }

        const string commentPrefix = "trusted comment: ";
        if (!sigLines[2].StartsWith(commentPrefix, StringComparison.Ordinal)) return "malformed trusted comment";
        byte[] comment = Encoding.UTF8.GetBytes(sigLines[2].Substring(commentPrefix.Length));

        byte[] key = new byte[32];
        byte[] signature = new byte[64];
        Array.Copy(keyRaw, 10, key, 0, 32);
        Array.Copy(sigRaw, 10, signature, 0, 64);

        // "ED" signs the BLAKE2b-512 digest (what Tauri writes); legacy "Ed" signs the file itself.
        byte[] message;
        if (sigRaw[0] == 0x45 && sigRaw[1] == 0x44)
        {
            using (FileStream payload = new FileStream(payloadPath, FileMode.Open, FileAccess.Read, FileShare.Read, 65536))
            {
                message = Blake2b512(payload);
            }
        }
        else if (sigRaw[0] == 0x45 && sigRaw[1] == 0x64)
        {
            message = File.ReadAllBytes(payloadPath);
        }
        else
        {
            return "unsupported signature algorithm";
        }
        if (!Verify(key, message, signature)) return "the signature does not match the download";

        byte[] signedComment = new byte[64 + comment.Length];
        Array.Copy(signature, 0, signedComment, 0, 64);
        Array.Copy(comment, 0, signedComment, 64, comment.Length);
        if (!Verify(key, signedComment, globalSignature)) return "the trusted comment signature does not match";
        return null;
    }

    private static string[] Lines(string base64)
    {
        byte[] raw = Decode(base64);
        if (raw == null) return null;
        return Encoding.UTF8.GetString(raw).Replace("\r", "").Split('\n');
    }

    private static byte[] Decode(string base64)
    {
        if (base64 == null) return null;
        try
        {
            return Convert.FromBase64String(base64.Trim());
        }
        catch (FormatException)
        {
            return null;
        }
    }

    private static byte[] Blake2b512(Stream input)
    {
        ulong[] h = (ulong[])Blake2bIv.Clone();
        // Parameter block: 64-byte digest, no key, fanout 1, depth 1.
        h[0] ^= 0x01010040UL;
        ulong[] m = new ulong[16];
        ulong[] v = new ulong[16];
        byte[] block = new byte[128];
        byte[] next = new byte[128];
        ulong total = 0;

        // The last block, even a full one, is compressed with the final flag, so one block is held back.
        int have = ReadBlock(input, block);
        while (have == 128)
        {
            int more = ReadBlock(input, next);
            if (more == 0) break;
            total += 128;
            Blake2bCompress(h, block, total, false, m, v);
            byte[] swap = block;
            block = next;
            next = swap;
            have = more;
        }
        total += (ulong)have;
        Array.Clear(block, have, 128 - have);
        Blake2bCompress(h, block, total, true, m, v);

        byte[] digest = new byte[64];
        for (int i = 0; i < 8; i++)
        {
            for (int j = 0; j < 8; j++) digest[i * 8 + j] = (byte)(h[i] >> (8 * j));
        }
        return digest;
    }

    private static int ReadBlock(Stream input, byte[] block)
    {
        int filled = 0;
        while (filled < block.Length)
        {
            int read = input.Read(block, filled, block.Length - filled);
            if (read <= 0) break;
            filled += read;
        }
        return filled;
    }

    private static void Blake2bCompress(ulong[] h, byte[] block, ulong total, bool last, ulong[] m, ulong[] v)
    {
        for (int i = 0; i < 16; i++)
        {
            int o = i * 8;
            m[i] = (ulong)block[o] | ((ulong)block[o + 1] << 8) | ((ulong)block[o + 2] << 16) | ((ulong)block[o + 3] << 24)
                | ((ulong)block[o + 4] << 32) | ((ulong)block[o + 5] << 40) | ((ulong)block[o + 6] << 48) | ((ulong)block[o + 7] << 56);
        }
        for (int i = 0; i < 8; i++)
        {
            v[i] = h[i];
            v[i + 8] = Blake2bIv[i];
        }
        // The byte counter is 128 bits wide; a file never fills the upper half (v[13]).
        v[12] ^= total;
        if (last) v[14] = ~v[14];

        for (int round = 0; round < 12; round++)
        {
            int s = (round % 10) * 16;
            Blake2bMix(v, 0, 4, 8, 12, m[Blake2bSigma[s]], m[Blake2bSigma[s + 1]]);
            Blake2bMix(v, 1, 5, 9, 13, m[Blake2bSigma[s + 2]], m[Blake2bSigma[s + 3]]);
            Blake2bMix(v, 2, 6, 10, 14, m[Blake2bSigma[s + 4]], m[Blake2bSigma[s + 5]]);
            Blake2bMix(v, 3, 7, 11, 15, m[Blake2bSigma[s + 6]], m[Blake2bSigma[s + 7]]);
            Blake2bMix(v, 0, 5, 10, 15, m[Blake2bSigma[s + 8]], m[Blake2bSigma[s + 9]]);
            Blake2bMix(v, 1, 6, 11, 12, m[Blake2bSigma[s + 10]], m[Blake2bSigma[s + 11]]);
            Blake2bMix(v, 2, 7, 8, 13, m[Blake2bSigma[s + 12]], m[Blake2bSigma[s + 13]]);
            Blake2bMix(v, 3, 4, 9, 14, m[Blake2bSigma[s + 14]], m[Blake2bSigma[s + 15]]);
        }
        for (int i = 0; i < 8; i++) h[i] ^= v[i] ^ v[i + 8];
    }

    private static void Blake2bMix(ulong[] v, int a, int b, int c, int d, ulong x, ulong y)
    {
        unchecked
        {
            v[a] = v[a] + v[b] + x;
            v[d] = RotateRight(v[d] ^ v[a], 32);
            v[c] = v[c] + v[d];
            v[b] = RotateRight(v[b] ^ v[c], 24);
            v[a] = v[a] + v[b] + y;
            v[d] = RotateRight(v[d] ^ v[a], 16);
            v[c] = v[c] + v[d];
            v[b] = RotateRight(v[b] ^ v[c], 63);
        }
    }

    private static ulong RotateRight(ulong value, int bits)
    {
        return (value >> bits) | (value << (64 - bits));
    }

    private static bool Verify(byte[] publicKey, byte[] message, byte[] signature)
    {
        if (publicKey == null || message == null || signature == null) return false;
        if (publicKey.Length != 32 || signature.Length != 64) return false;

        Point a = DecodePoint(publicKey);
        byte[] rBytes = new byte[32];
        byte[] sBytes = new byte[32];
        Array.Copy(signature, 0, rBytes, 0, 32);
        Array.Copy(signature, 32, sBytes, 0, 32);
        Point r = DecodePoint(rBytes);
        if (a == null || r == null) return false;

        BigInteger s = FromLittleEndian(sBytes);
        if (s >= L) return false;

        byte[] input = new byte[64 + message.Length];
        Array.Copy(rBytes, 0, input, 0, 32);
        Array.Copy(publicKey, 0, input, 32, 32);
        Array.Copy(message, 0, input, 64, message.Length);
        byte[] digest;
        using (SHA512 sha = SHA512.Create())
        {
            digest = sha.ComputeHash(input);
        }
        BigInteger h = BigInteger.Remainder(FromLittleEndian(digest), L);

        Point left = ScalarMultiply(s, Base);
        Point right = Add(r, ScalarMultiply(h, a));
        return SameProjective(MultiplyByEight(left), MultiplyByEight(right));
    }

    private static byte[] BaseEncoding()
    {
        byte[] encoded = new byte[32];
        for (int i = 0; i < 32; i++) encoded[i] = 0x66;
        encoded[0] = 0x58;
        return encoded;
    }

    private static BigInteger FieldMod(BigInteger value)
    {
        BigInteger result = BigInteger.Remainder(value, P);
        if (result.Sign < 0) result += P;
        return result;
    }

    private static BigInteger Inverse(BigInteger value)
    {
        return BigInteger.ModPow(FieldMod(value), P - 2, P);
    }

    private static BigInteger FromLittleEndian(byte[] bytes)
    {
        byte[] padded = new byte[bytes.Length + 1];
        Array.Copy(bytes, padded, bytes.Length);
        return new BigInteger(padded);
    }

    private static Point DecodePoint(byte[] encoded)
    {
        if (encoded.Length != 32) return null;
        int sign = (encoded[31] >> 7) & 1;
        byte[] yBytes = (byte[])encoded.Clone();
        yBytes[31] = (byte)(yBytes[31] & 0x7f);
        BigInteger y = FromLittleEndian(yBytes);
        if (y >= P) return null;

        BigInteger y2 = FieldMod(y * y);
        BigInteger u = FieldMod(y2 - 1);
        BigInteger v = FieldMod(D * y2 + 1);
        BigInteger v3 = FieldMod(v * v * v);
        BigInteger v7 = FieldMod(v3 * v3 * v);
        BigInteger x = FieldMod(u * v3 * BigInteger.ModPow(FieldMod(u * v7), (P - 5) / 8, P));

        BigInteger check = FieldMod(v * x * x);
        if (check != FieldMod(u))
        {
            if (check != FieldMod(-u)) return null;
            x = FieldMod(x * SqrtM1);
        }
        if (x.IsZero && sign == 1) return null;
        int xSign = x.IsEven ? 0 : 1;
        if (xSign != sign) x = FieldMod(-x);
        return new Point(x, y, BigInteger.One, FieldMod(x * y));
    }

    // Extended twisted Edwards coordinates, unified addition (a = -1).
    private static Point Add(Point p, Point q)
    {
        BigInteger a = FieldMod((p.Y - p.X) * (q.Y - q.X));
        BigInteger b = FieldMod((p.Y + p.X) * (q.Y + q.X));
        BigInteger c = FieldMod(p.T * q.T * 2 * D);
        BigInteger dd = FieldMod(p.Z * q.Z * 2);
        BigInteger e = b - a;
        BigInteger f = dd - c;
        BigInteger g = dd + c;
        BigInteger h = b + a;
        return new Point(FieldMod(e * f), FieldMod(g * h), FieldMod(f * g), FieldMod(e * h));
    }

    private static Point ScalarMultiply(BigInteger scalar, Point point)
    {
        Point result = new Point(BigInteger.Zero, BigInteger.One, BigInteger.One, BigInteger.Zero);
        for (int bit = 255; bit >= 0; bit--)
        {
            result = Add(result, result);
            if (!((scalar >> bit) & BigInteger.One).IsZero) result = Add(result, point);
        }
        return result;
    }

    private static Point MultiplyByEight(Point p)
    {
        Point q = Add(p, p);
        q = Add(q, q);
        return Add(q, q);
    }

    private static bool SameProjective(Point p, Point q)
    {
        return FieldMod(p.X * q.Z - q.X * p.Z).IsZero && FieldMod(p.Y * q.Z - q.Y * p.Z).IsZero;
    }
}
'@

  # Downloads go over HTTPS only, as in public/install.sh. Plain HTTP is accepted from this
  # machine alone, and only when a test override names the server.
  function Assert-DialDownloadUrl {
    param([string] $Url)
    if ($Url -match '^https://') { return }
    if (($Url -match '^http://(127\.0\.0\.1|localhost):') -and ($env:DIAL_CLI_INSTALL_URL -or $env:DIAL_DESKTOP_BASE_URL)) { return }
    throw "Refusing non-HTTPS URL: $Url"
  }

  function Confirm-DialDesktopSignature {
    param([string] $Path, [string] $Signature, [string] $PublicKey)
    if (-not ('DialDesktopMinisignV1' -as [type])) {
      Add-Type -TypeDefinition $minisignSource -ReferencedAssemblies ([System.Numerics.BigInteger].Assembly.Location), ([System.Security.Cryptography.SHA512].Assembly.Location)
    }
    $problem = [DialDesktopMinisignV1]::Check($Path, $Signature, $PublicKey)
    if ($problem) {
      throw "Dial Desktop signature verification failed: $problem. Nothing was installed."
    }
  }

  $tagPattern = '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$'
  $desktopOnly = ($env:DIAL_DESKTOP_ONLY -eq '1')
  $cliOnly = (-not $desktopOnly) -and (($env:DIAL_CLI_ONLY -eq '1') -or ($env:DIAL_INSTALL_DESKTOP -eq '0'))
  # Dial Desktop asked for by name: a Desktop that cannot be installed is then an error, not a skipped step.
  $desktopRequested = $desktopOnly -or ($env:DIAL_INSTALL_DESKTOP -eq '1')
  # Backward compatibility: Dial Desktop's in-app engine installer invokes this URL
  # with DIAL_INSTALL_DIR and DIAL_NO_MODIFY_PATH=1. Keep that path CLI-only so a
  # running Desktop app never tries to overwrite itself.
  if (-not $desktopOnly -and -not $cliOnly -and ($env:DIAL_INSTALL_DESKTOP -ne '1') -and $env:DIAL_INSTALL_DIR -and ($env:DIAL_NO_MODIFY_PATH -eq '1')) {
    $cliOnly = $true
  }

  $cliVersion = if ($env:DIAL_VERSION -and ($env:DIAL_VERSION -ne 'latest')) {
    if ($env:DIAL_VERSION -notmatch $tagPattern) {
      throw "Invalid DIAL_VERSION tag: $($env:DIAL_VERSION)"
    }
    $env:DIAL_VERSION
  } else {
    $null
  }

  if (-not $desktopOnly) {
    $cliUrl = if ($env:DIAL_CLI_INSTALL_URL) {
      $env:DIAL_CLI_INSTALL_URL
    } elseif ($cliVersion) {
      "https://github.com/KiidxAtlas/dial/releases/download/$cliVersion/install.ps1"
    } else {
      'https://github.com/KiidxAtlas/dial/releases/latest/download/install.ps1'
    }

    Write-Host '==> Installing dial CLI...'
    Assert-DialDownloadUrl $cliUrl
    $cliScript = Invoke-RestMethod -UseBasicParsing -Uri $cliUrl -Headers @{ 'User-Agent' = 'dial-installer' }
    # Desktop is handled below, so the CLI script leaves its own hint out.
    $previousHint = $env:DIAL_DESKTOP_HINT
    $env:DIAL_DESKTOP_HINT = '0'
    try {
      if ($cliVersion) {
        & ([scriptblock]::Create($cliScript)) -Version $cliVersion
      } else {
        Invoke-Expression $cliScript
      }
    } finally {
      $env:DIAL_DESKTOP_HINT = $previousHint
    }
  }

  if ($cliOnly) {
    Write-Host 'Skipped Dial Desktop: only the CLI was requested. To add it, set $env:DIAL_DESKTOP_ONLY = ''1'' and run the installer again.'
    return
  }

  $desktopVersion = if ($env:DIAL_DESKTOP_VERSION -and ($env:DIAL_DESKTOP_VERSION -ne 'latest')) {
    $tag = $env:DIAL_DESKTOP_VERSION -replace '^desktop-', ''
    if ($tag -notmatch $tagPattern) {
      throw "Invalid DIAL_DESKTOP_VERSION tag: $($env:DIAL_DESKTOP_VERSION)"
    }
    "desktop-$tag"
  } else {
    $null
  }

  $desktopBase = if ($env:DIAL_DESKTOP_BASE_URL) {
    $env:DIAL_DESKTOP_BASE_URL.TrimEnd('/')
  } elseif ($desktopVersion) {
    "https://github.com/KiidxAtlas/dial/releases/download/$desktopVersion"
  } else {
    'https://dial.rootatlas.dev/desktop-update'
  }

  # The operating system's architecture, not this process's: 32-bit PowerShell on 64-bit
  # Windows still installs the 64-bit app.
  $osArch = $null
  try {
    $osArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
  } catch {
    # .NET Framework before 4.7.1 has no RuntimeInformation.
    $osArch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
  }
  $isArm64 = ($osArch -eq 'Arm64')
  if (-not $isArm64 -and ($osArch -notin @('X64', 'AMD64'))) {
    throw "Dial Desktop is published for 64-bit Windows only (x64 and ARM64); this system is '$osArch'. Dial Desktop was not installed."
  }

  $archLabel = if ($isArm64) { 'arm64' } else { 'x64' }
  Write-Host "==> Installing Dial Desktop for Windows ($archLabel)..."

  Assert-DialDownloadUrl "$desktopBase/latest.json"
  $manifest = Invoke-RestMethod -UseBasicParsing -Uri "$desktopBase/latest.json" -Headers @{ 'User-Agent' = 'dial-installer' }
  if ($manifest -is [string]) {
    $manifest = $manifest | ConvertFrom-Json
  }
  $platforms = $manifest.platforms
  $keys = if ($isArm64) {
    # Prefer native ARM64 builds; fall back to x64 (runs under Windows ARM64 emulation) if not yet published.
    @('windows-aarch64-nsis', 'windows-arm64-nsis', 'windows-aarch64', 'windows-arm64', 'windows-x86_64-nsis', 'windows-x86_64')
  } else {
    @('windows-x86_64-nsis', 'windows-x86_64')
  }

  $entry = $null
  $matchedKey = $null
  foreach ($key in $keys) {
    if ($platforms -and ($platforms.PSObject.Properties.Name -contains $key)) {
      $candidate = $platforms.$key
      if ($candidate -and $candidate.url) {
        $entry = $candidate
        $matchedKey = $key
        break
      }
    }
  }

  if (-not $entry) {
    if ($desktopRequested) {
      throw "No Windows desktop installer is published for $archLabel in this release. Dial Desktop was not installed."
    }
    Write-Host "Skipped Dial Desktop: this release has no Windows app for $archLabel."
    return
  }

  if ($isArm64 -and ($matchedKey -like 'windows-x86_64*')) {
    Write-Host '    Native Windows ARM64 build not published in this release; using x64 installer (runs via Windows ARM64 emulation).'
  }

  Assert-DialDownloadUrl $entry.url
  if (-not $entry.signature) {
    throw "The Dial Desktop release manifest has no signature for $matchedKey. Nothing was installed."
  }
  $desktopPubkey = if ($env:DIAL_DESKTOP_PUBKEY) { $env:DIAL_DESKTOP_PUBKEY } else { $defaultDesktopPubkey }

  $tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("dial-desktop-install-" + [System.Guid]::NewGuid().ToString('N'))
  New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null
  try {
    $isMsi = $entry.url -match '\.msi(\?|$)'
    $setupPath = Join-Path $tmpDir $(if ($isMsi) { 'Dial-setup.msi' } else { 'Dial-setup.exe' })
    Write-Host '    Downloading the Dial Desktop installer...'
    Invoke-WebRequest -UseBasicParsing -Uri $entry.url -Headers @{ 'User-Agent' = 'dial-installer' } -OutFile $setupPath
    Write-Host '    Verifying Dial Desktop...'

    # The release key signs each installer, so this ties the download to Dial's own release.
    # Authenticode alone only says that some publisher Windows trusts signed the file.
    Confirm-DialDesktopSignature -Path $setupPath -Signature ([string]$entry.signature) -PublicKey $desktopPubkey
    Write-Host '    Verified Dial Desktop release signature.'

    if ($env:DIAL_ALLOW_UNSIGNED_INSTALL -ne '1') {
      $sig = Get-AuthenticodeSignature -FilePath $setupPath
      if ($sig.Status -ne 'Valid') {
        throw "Dial Desktop installer failed Authenticode signature check ($($sig.Status))."
      }
      if (-not $sig.SignerCertificate -or $sig.SignerCertificate.GetNameInfo('SimpleName', $false) -cne $desktopPublisher) {
        throw "Dial Desktop installer Authenticode publisher does not match '$desktopPublisher'."
      }
    }

    Write-Host '    Running the Dial Desktop installer...'
    if ($isMsi) {
      # Start-Process joins the arguments with spaces, so a path with a space needs its own quotes.
      $proc = Start-Process -FilePath 'msiexec.exe' -ArgumentList @('/i', "`"$setupPath`"", '/qn', '/norestart') -Wait -PassThru
    } else {
      $proc = Start-Process -FilePath $setupPath -ArgumentList '/S' -Wait -PassThru
    }
    if ($proc.ExitCode -ne 0) {
      throw "Dial Desktop installer exited with code $($proc.ExitCode)."
    }
    Write-Host '    Installed Dial Desktop (open Dial from the Start menu).'
    if ($desktopOnly) {
      Write-Host 'Skipped the dial CLI: only Desktop was requested. To add it, set $env:DIAL_DESKTOP_ONLY = ''0'' and $env:DIAL_CLI_ONLY = ''1'', then run the installer again.'
    }
    Write-Host 'Next: choose a local model or a hosted provider when Dial first opens.'
  } finally {
    Remove-Item -Path $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
  }
}
