@echo off
@rem Copied from octane-twitch tools/zig-cc-armv7.cmd @707dd4c
rem Copied from ytnative (GPL-3.0-or-later).
rem Linker/compiler shim: see zigcc.py
python "%~dp0zigcc.py" %*
