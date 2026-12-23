#!/usr/bin/env python3
"""修正 macOS 27 的新 ld 产物：LINKEDIT 字符串池（LC_SYMTAB.stroff）未按
8 字节对齐，dyld 以 "mis-aligned LINKEDIT string pool" 拒绝 dlopen。

rustc 1.97 + Xcode 27 (ld-27200) 为 ruffle_libretro 这类大符号表 dylib
生成的 LC_SYMTAB.stroff % 8 == 4；插入 4 字节 0 对齐后，code signature
的偏移又变成非 16 对齐（dyld: "mis-aligned LINKEDIT content 'unknown'"），
需再在 code signature 前补 padding 并把 >= 该点的引用偏移一并后移。

处理完必须重新 ad-hoc 签名：codesign -f -s - <dylib>。

用法：fix-macho-string-align.py <dylib>
"""
import struct
import sys


def bump_fields(d, start, delta):
    """把 load command 中值 >= start 的 4 字节对齐 u32 偏移字段 +delta。"""
    ncmds = struct.unpack("<I", d[16:20])[0]
    off = 32
    for _ in range(ncmds):
        cmd, cs = struct.unpack("<II", d[off:off + 8])
        body = bytearray(d[off + 8:off + cs])
        for i in range(0, len(body) - 3, 4):
            v = struct.unpack("<I", body[i:i + 4])[0]
            if start <= v < 0x20000000:
                struct.pack_into("<I", body, i, v + delta)
        d[off + 8:off + cs] = body
        off += cs


def main(path):
    d = bytearray(open(path, "rb").read())
    ncmds = struct.unpack("<I", d[16:20])[0]
    off = 32
    st = None
    sig = None
    for _ in range(ncmds):
        cmd, cs = struct.unpack("<II", d[off:off + 8])
        if cmd == 0x2:  # LC_SYMTAB
            st = struct.unpack("<I", d[off + 16:off + 20])[0]
        if cmd == 0x1D:  # LC_CODE_SIGNATURE
            sig = struct.unpack("<I", d[off + 8:off + 12])[0]
        off += cs
    if st is None or sig is None:
        print("no LC_SYMTAB/LC_CODE_SIGNATURE:", path)
        return 1
    if st % 8 == 0:
        print("string pool already 8-byte aligned; nothing to do")
        return 0

    # 1) 字符串池前插 4 字节 0，把池对齐到 8；>= st 的偏移字段 +4
    d[st:st] = b"\0" * 4
    bump_fields(d, st, 4)

    # 2) code signature 需 16 对齐：插 4 后偏移为 sig+4，再补 need 字节
    sig2 = sig + 4
    need = (16 - (sig2 % 16)) % 16
    if need:
        d[sig2:sig2] = b"\0" * need
        bump_fields(d, sig2, need)

    # 3) __LINKEDIT filesize 加上两次插入的总字节数
    total = 4 + need
    ncmds = struct.unpack("<I", d[16:20])[0]
    off = 32
    for _ in range(ncmds):
        cmd, cs = struct.unpack("<II", d[off:off + 8])
        if cmd == 0x19:  # LC_SEGMENT_64
            if d[off + 8:off + 24].split(b"\0")[0] == b"__LINKEDIT":
                fs = struct.unpack("<Q", d[off + 48:off + 56])[0]
                struct.pack_into("<Q", d, off + 48, fs + total)
        off += cs

    open(path, "wb").write(d)
    print(f"aligned string pool (stroff {st}->{st + 4}, +{total} bytes); re-sign with codesign")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print(__doc__)
        sys.exit(2)
    sys.exit(main(sys.argv[1]))
