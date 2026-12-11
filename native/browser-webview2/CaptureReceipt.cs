using System.Buffers.Binary;
using System.Security.Cryptography;
using System.Text.Json;

internal static class CaptureReceipt
{
    internal const int Limit = 8 * 1024 * 1024;
    private static readonly byte[] Signature = [137, 80, 78, 71, 13, 10, 26, 10];

    internal static byte[] Validate(MemoryStream stream)
    {
        if (stream.Length is < 45 or > Limit)
            throw new InvalidDataException("Capture size exceeds the limit.");
        byte[] png = stream.ToArray();
        if (!png.AsSpan(0, 8).SequenceEqual(Signature)
            || BinaryPrimitives.ReadUInt32BigEndian(png.AsSpan(8, 4)) != 13
            || !png.AsSpan(12, 4).SequenceEqual("IHDR"u8))
            throw new InvalidDataException("Invalid capture header.");
        uint width = BinaryPrimitives.ReadUInt32BigEndian(png.AsSpan(16, 4));
        uint height = BinaryPrimitives.ReadUInt32BigEndian(png.AsSpan(20, 4));
        if (width is < 1 or > 2048 || height is < 1 or > 2048)
            throw new InvalidDataException("Invalid capture dimensions.");
        // Decode the bounded engine output before publishing any bytes.
        using var buffer = new MemoryStream(png, writable: false);
        using var image = System.Drawing.Image.FromStream(buffer, false, true);
        if (image.Width != width || image.Height != height
            || image.RawFormat.Guid != System.Drawing.Imaging.ImageFormat.Png.Guid)
            throw new InvalidDataException("Invalid capture image.");
        return png;
    }

    internal static string Json(byte[] png, bool visual = false) => JsonSerializer.Serialize(new
    {
        schema = 1,
        type = visual ? "static_artifact_viewport_png" : "inert_source_viewport_png",
        bytes = png.Length,
        sha256 = Convert.ToHexString(SHA256.HashData(png)).ToLowerInvariant(),
        png_base64 = Convert.ToBase64String(png),
    });
}
