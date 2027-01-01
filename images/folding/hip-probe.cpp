// Tries AMD's HIP on the graphics before Folding@home is given it: compiles a small program the way
// the science program does, runs it, and looks at what it computed. Exit 0 means it works.
#include <hip/hip_runtime.h>
#include <hip/hiprtc.h>

#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

static void check(bool ok, const char *what) {
  if (!ok) {
    fprintf(stderr, "HIP check: %s failed\n", what);
    exit(1);
  }
}

static const char *kSource = R"(
extern "C" __global__ void add(int *a, int n) {
  int i = blockIdx.x * blockDim.x + threadIdx.x;
  if (i < n) a[i] += i;
}
)";

int main() {
  int devices = 0;
  check(hipGetDeviceCount(&devices) == hipSuccess && devices > 0, "finding the graphics");
  hipDeviceProp_t props;
  check(hipGetDeviceProperties(&props, 0) == hipSuccess, "asking about the graphics");

  hiprtcProgram program;
  check(hiprtcCreateProgram(&program, kSource, "probe.hip", 0, nullptr, nullptr) == HIPRTC_SUCCESS,
        "starting the compiler");
  std::string arch = std::string("--offload-arch=") + props.gcnArchName;
  const char *options[] = {arch.c_str()};
  check(hiprtcCompileProgram(program, 1, options) == HIPRTC_SUCCESS, "compiling");
  size_t size = 0;
  check(hiprtcGetCodeSize(program, &size) == HIPRTC_SUCCESS && size > 0, "reading the compiled code");
  std::vector<char> code(size);
  check(hiprtcGetCode(program, code.data()) == HIPRTC_SUCCESS, "reading the compiled code");

  hipModule_t module;
  hipFunction_t add;
  check(hipModuleLoadData(&module, code.data()) == hipSuccess, "loading the compiled code");
  check(hipModuleGetFunction(&add, module, "add") == hipSuccess, "loading the compiled code");

  int n = 4096;
  std::vector<int> numbers(n, 1);
  void *buffer = nullptr;
  check(hipMalloc(&buffer, n * sizeof(int)) == hipSuccess, "taking graphics memory");
  check(hipMemcpyHtoD(buffer, numbers.data(), n * sizeof(int)) == hipSuccess,
        "copying to the graphics");
  void *args[] = {&buffer, &n};
  check(hipModuleLaunchKernel(add, 64, 1, 1, 64, 1, 1, 0, nullptr, args, nullptr) == hipSuccess,
        "running");
  check(hipDeviceSynchronize() == hipSuccess, "running");
  check(hipMemcpyDtoH(numbers.data(), buffer, n * sizeof(int)) == hipSuccess,
        "copying from the graphics");
  for (int i = 0; i < n; i++) check(numbers[i] == i + 1, "the answer");
  puts("HIP check: it works");
  return 0;
}
