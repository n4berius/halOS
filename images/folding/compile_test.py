"""Compiles a small OpenCL program for Strix Halo's graphics with AMD's compiler library, the steps
the driver takes when a science program hands it its kernels. It needs no graphics chip. See test.sh.

The program says again what one of the compiler's own headers says already, as the science programs
do. Only then does the compiler open that header, and it fails if the image doesn't have it."""
import ctypes as c
import glob
import sys

SOURCE, DIAGNOSTIC, LOG, BC, RELOCATABLE, EXECUTABLE = 1, 4, 5, 6, 7, 8
OPENCL_1_2, OPENCL_2_0 = 1, 2
ADD_PRECOMPILED_HEADERS, LINK_BC_TO_BC, CODEGEN, LINK_EXECUTABLE, COMPILE_WITH_DEVICE_LIBS = 1, 3, 4, 7, 0xC

lib = c.CDLL(glob.glob("/usr/lib/x86_64-linux-gnu/libamd_comgr.so.*")[0])


class Handle(c.Structure):
    _fields_ = [("handle", c.c_uint64)]


def call(name, *args):
    status = getattr(lib, "amd_comgr_" + name)(*args)
    if status:
        sys.exit(f"{name} failed with {status}")


def data(kind, name, content):
    d = Handle()
    call("create_data", kind, c.byref(d))
    call("set_data", d, c.c_size_t(len(content)), content)
    call("set_data_name", d, name)
    return d


def data_set(*items):
    s = Handle()
    call("create_data_set", c.byref(s))
    for d in items:
        call("data_set_add", s, d)
    return s


def read(s, kind):
    n = c.c_size_t()
    call("action_data_count", s, kind, c.byref(n))
    all = []
    for i in range(n.value):
        d, size = Handle(), c.c_size_t()
        call("action_data_get_data", s, kind, c.c_size_t(i), c.byref(d))
        call("get_data", d, c.byref(size), None)
        buffer = c.create_string_buffer(size.value)
        call("get_data", d, c.byref(size), buffer)
        all.append(buffer.raw)
    return all


def act(language, action, source, options=()):
    info, result = Handle(), Handle()
    call("create_action_info", c.byref(info))
    call("action_info_set_isa_name", info, b"amdgcn-amd-amdhsa--gfx1151")
    call("action_info_set_language", info, language)
    listed = (c.c_char_p * len(options))(*options)
    call("action_info_set_option_list", info, listed, c.c_size_t(len(options)))
    call("action_info_set_logging", info, True)
    call("create_data_set", c.byref(result))
    status = lib.amd_comgr_do_action(action, info, source, result)
    if status:
        for said in read(result, DIAGNOSTIC) + read(result, LOG):
            print(said.decode(errors="replace"))
        sys.exit(f"step {action} of compiling failed")
    return result


# Built-ins that need the math that comes with the driver, double precision and 64-bit atomics, which
# the science programs use.
kernel = b"""
#define M_PI 3.14159265358979323846
#define M_PI_F 3.14159265f
#pragma OPENCL EXTENSION cl_khr_fp64 : enable
#pragma OPENCL EXTENSION cl_khr_int64_base_atomics : enable
__kernel void k(__global float *a, __global int *n, __global long *sum) {
    size_t i = get_global_id(0);
    a[i] = native_sqrt(a[i]) + exp(a[i]) * erfc(a[i]);
    atomic_add(n, convert_int_rte(a[i]));
    atom_add(sum, (long)(sqrt((double)a[i]) * 0x100000000));
}
"""
options = [b"-O3", b"-cl-mad-enable"]
source = data_set(data(SOURCE, b"kernel.cl", kernel))
# The science programs are OpenCL 1.2, and the driver's own helper programs 2.0.
for language in (OPENCL_1_2, OPENCL_2_0):
    with_headers = act(language, ADD_PRECOMPILED_HEADERS, source)
    bc = act(language, COMPILE_WITH_DEVICE_LIBS, with_headers, options)
    linked = act(language, LINK_BC_TO_BC, bc)
    relocatable = act(language, CODEGEN, linked, options)
    program = read(act(language, LINK_EXECUTABLE, relocatable), EXECUTABLE)
    if len(program) != 1 or not program[0].startswith(b"\x7fELF"):
        sys.exit("no program came out")
print("An OpenCL program compiles for gfx1151.")
