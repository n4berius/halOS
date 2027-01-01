"""Compiles a small HIP program for Strix Halo's graphics with ROCm 6.4.4's compiler front, which
hands it to Ubuntu's compiler library. It needs no graphics chip. See test.sh."""
import ctypes as c
import sys

hip = c.CDLL("libhiprtc.so.6")
source = b"""
extern "C" __global__ void add(float4 *a, int n) {
  int i = blockIdx.x * blockDim.x + threadIdx.x;
  if (i < n) { a[i].x += sqrt(a[i].y); atomicAdd((unsigned long long *)a, 1ULL); }
}
"""
program, size = c.c_void_p(), c.c_size_t()
if hip.hiprtcCreateProgram(c.byref(program), source, b"t.hip", 0, None, None):
    sys.exit("the HIP compiler does not start")
options = (c.c_char_p * 2)(b"-O3", b"--offload-arch=gfx1151")
failed = hip.hiprtcCompileProgram(program, 2, options)
hip.hiprtcGetProgramLogSize(program, c.byref(size))
said = c.create_string_buffer(size.value + 1)
hip.hiprtcGetProgramLog(program, said)
print(said.value.decode(errors="replace"), end="")
if failed or hip.hiprtcGetCodeSize(program, c.byref(size)) or not size.value:
    sys.exit("no HIP program came out")
print("A HIP program compiles for gfx1151.")
