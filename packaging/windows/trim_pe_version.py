#!/usr/bin/env python3
"""Trim trailing space padding from PE RT_VERSION StringFileInfo values in place.

Inno Setup's SetupLdr.version.rc pre-allocates fixed-width space-padded
placeholders for StringFileInfo entries (e.g. 60 spaces for ProductName, 50 for
ProductVersion) and overwrites only the prefix without NUL-terminating. Windows
FileVersionInfo and SignPath's PE metadata restrictions read those trailing
spaces verbatim and reject exact matches like product-name="RAWmakase".

This tool clears trailing UTF-16LE spaces to NULs and updates each String
entry's wValueLength in place (keeping wLength, file size, section layout and
Inno Setup's appended payload untouched), then refreshes the PE header checksum.

  python3 packaging/windows/trim_pe_version.py path/to/installer-setup.exe
"""
import argparse
from pathlib import Path
import struct
import sys


RT_VERSION = 16


def align4(value: int) -> int:
    return (value + 3) & ~3


def rva_to_offset(rva: int, sections: list[tuple[int, int, int]]) -> int:
    for vaddr, span, raw_ptr in sections:
        if vaddr <= rva < vaddr + span:
            return raw_ptr + (rva - vaddr)
    raise ValueError(f"RVA {rva:#x} does not fall inside any PE section")


def pe_checksum(data: bytearray, checksum_offset: int) -> int:
    """Compute the standard Windows PE checksum (CheckSumMappedFile)."""
    total = 0
    length = len(data)
    limit = length & ~1
    for i in range(0, limit, 2):
        if i == checksum_offset or i == checksum_offset + 2:
            continue
        word = data[i] | (data[i + 1] << 8)
        total += word
        total = (total & 0xFFFF) + (total >> 16)
    if length & 1:
        total += data[-1]
        total = (total & 0xFFFF) + (total >> 16)
    total = (total & 0xFFFF) + (total >> 16)
    return (total + length) & 0xFFFFFFFF


def find_version_resources(data: bytes, rsrc_off: int, sections: list[tuple[int, int, int]]) -> list[tuple[int, int]]:
    def iter_entries(dir_off: int) -> list[tuple[int, int]]:
        named_count, id_count = struct.unpack_from("<HH", data, dir_off + 12)
        entries = []
        pos = dir_off + 16
        for _ in range(named_count + id_count):
            name_or_id, offset_to_data = struct.unpack_from("<II", data, pos)
            entries.append((name_or_id, offset_to_data))
            pos += 8
        return entries

    results = []
    for type_id, type_data in iter_entries(rsrc_off):
        if type_id != RT_VERSION or not (type_data & 0x80000000):
            continue
        name_dir = rsrc_off + (type_data & 0x7FFFFFFF)
        for _, name_data in iter_entries(name_dir):
            if not (name_data & 0x80000000):
                continue
            lang_dir = rsrc_off + (name_data & 0x7FFFFFFF)
            for _, lang_data in iter_entries(lang_dir):
                if lang_data & 0x80000000:
                    continue
                entry_off = rsrc_off + lang_data
                data_rva, data_size = struct.unpack_from("<II", data, entry_off)
                results.append((rva_to_offset(data_rva, sections), data_size))
    return results


def read_utf16z(data: bytes, offset: int, end: int) -> tuple[str, int]:
    pos = offset
    while pos + 2 <= end:
        if data[pos] == 0 and data[pos + 1] == 0:
            return data[offset:pos].decode("utf-16-le"), pos + 2
        pos += 2
    raise ValueError(f"Unterminated UTF-16LE string at {offset:#x}")


def trim_version_block(data: bytearray, block_off: int, block_size: int) -> dict[str, str]:
    block_end = block_off + block_size
    w_len, w_val_len, _ = struct.unpack_from("<HHH", data, block_off)
    root_end = min(block_end, block_off + w_len)
    key, pos = read_utf16z(data, block_off + 6, root_end)
    if key != "VS_VERSION_INFO":
        raise ValueError(f"Expected VS_VERSION_INFO, found {key!r}")
    pos = align4(pos)
    pos = align4(pos + w_val_len)

    trimmed: dict[str, str] = {}
    while pos + 6 <= root_end:
        c_len, c_val_len, _ = struct.unpack_from("<HHH", data, pos)
        if c_len < 6:
            break
        c_end = min(root_end, pos + c_len)
        c_key, c_pos = read_utf16z(data, pos + 6, c_end)
        if c_key == "StringFileInfo":
            t_pos = align4(c_pos)
            while t_pos + 6 <= c_end:
                t_len, _, _ = struct.unpack_from("<HHH", data, t_pos)
                if t_len < 6:
                    break
                t_end = min(c_end, t_pos + t_len)
                _, s_pos = read_utf16z(data, t_pos + 6, t_end)
                s_pos = align4(s_pos)
                while s_pos + 6 <= t_end:
                    s_len, s_val_len, s_type = struct.unpack_from("<HHH", data, s_pos)
                    if s_len < 6:
                        break
                    s_end = min(t_end, s_pos + s_len)
                    s_key, val_pos = read_utf16z(data, s_pos + 6, s_end)
                    val_pos = align4(val_pos)
                    if s_type == 1 and val_pos < s_end:
                        max_bytes = s_end - val_pos
                        declared_bytes = min(max_bytes, s_val_len * 2) if s_val_len else max_bytes
                        raw = bytes(data[val_pos : val_pos + declared_bytes])
                        # Decode up to the first NUL terminator if present.
                        units = len(raw) // 2
                        chars = raw[: units * 2].decode("utf-16-le")
                        nul = chars.find("\x00")
                        text = chars[:nul] if nul != -1 else chars
                        stripped = text.rstrip(" ")
                        if stripped != text:
                            new_bytes = (stripped + "\x00").encode("utf-16-le")
                            if len(new_bytes) <= max_bytes:
                                data[val_pos : val_pos + max_bytes] = new_bytes + b"\x00" * (max_bytes - len(new_bytes))
                                struct.pack_into("<H", data, s_pos + 2, len(new_bytes) // 2)
                                trimmed[s_key] = stripped
                    s_pos = align4(s_end)
                t_pos = align4(t_end)
        pos = align4(c_end)
    return trimmed


def trim_pe_file(path: Path) -> dict[str, str]:
    data = bytearray(path.read_bytes())
    if len(data) < 0x40 or data[:2] != b"MZ":
        raise ValueError(f"{path} is not a PE file")
    pe_off = struct.unpack_from("<I", data, 0x3C)[0]
    if data[pe_off : pe_off + 4] != b"PE\0\0":
        raise ValueError(f"{path} has no PE signature at {pe_off:#x}")

    num_sections = struct.unpack_from("<H", data, pe_off + 6)[0]
    opt_size = struct.unpack_from("<H", data, pe_off + 20)[0]
    opt_off = pe_off + 24
    magic = struct.unpack_from("<H", data, opt_off)[0]
    if magic == 0x10B:
        dd_off = opt_off + 96
    elif magic == 0x20B:
        dd_off = opt_off + 112
    else:
        raise ValueError(f"{path}: unsupported PE optional header magic {magic:#x}")

    sec_rva, sec_size = struct.unpack_from("<II", data, dd_off + 4 * 8)
    if sec_rva != 0 or sec_size != 0:
        raise ValueError(f"{path} is already Authenticode-signed; refusing to modify")

    rsrc_rva, rsrc_size = struct.unpack_from("<II", data, dd_off + 2 * 8)
    if rsrc_rva == 0 or rsrc_size == 0:
        raise ValueError(f"{path} has no resource directory")

    sections: list[tuple[int, int, int]] = []
    sec_table = opt_off + opt_size
    for i in range(num_sections):
        entry = sec_table + i * 40
        vsize, vaddr, raw_size, raw_ptr = struct.unpack_from("<IIII", data, entry + 8)
        sections.append((vaddr, max(vsize, raw_size), raw_ptr))

    rsrc_off = rva_to_offset(rsrc_rva, sections)
    blocks = find_version_resources(data, rsrc_off, sections)
    if not blocks:
        raise ValueError(f"{path} has no RT_VERSION resource")

    trimmed: dict[str, str] = {}
    for block_off, block_size in blocks:
        trimmed.update(trim_version_block(data, block_off, block_size))

    if trimmed:
        checksum_offset = opt_off + 64
        checksum = pe_checksum(data, checksum_offset)
        struct.pack_into("<I", data, checksum_offset, checksum)
        path.write_bytes(data)
    return trimmed


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("pe_file", type=Path)
    args = parser.parse_args()
    trimmed = trim_pe_file(args.pe_file)
    for key, value in sorted(trimmed.items()):
        print(f"Trimmed {key}={value!r}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
