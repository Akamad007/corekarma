#include <cuda.h>
#include <dirent.h>
#include <dlfcn.h>
#include <endian.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <net/if.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <unistd.h>

enum {
    WORKLOAD_ID = 65532,
    MAX_ELEMENTS = 1048576,
    MAX_OFFSET = 65535,
    THREADS_PER_BLOCK = 128,
    CUDA_OOM_EXIT = 86,
};

// Load only the driver provided by the supervisor's compute-only CDI
// configuration. The image contains neither CUDA stub libraries nor a driver.
#define SYMBOL(name) SYMBOL_EXPANDED(name)
#define SYMBOL_EXPANDED(name) #name
#define LOAD(name) \
    __typeof__(&name) p_##name = (__typeof__(&name))dlsym(driver, SYMBOL(name)); \
    if (!p_##name) exit(EXIT_FAILURE)
#define CUDA(call) check_cuda(p_##call)

static void require(int condition)
{
    if (!condition) exit(EXIT_FAILURE);
}

static void check_cuda(CUresult result)
{
    if (result == CUDA_ERROR_OUT_OF_MEMORY) exit(CUDA_OOM_EXIT);
    require(result == CUDA_SUCCESS);
}

static void check_sandbox(void)
{
    static const char *const denied[] = {
        "/dev/dri", "/dev/kfd", "/dev/kvm", "/dev/mem", "/run/docker.sock",
        "/var/run/docker.sock", "/run/containerd/containerd.sock",
    };
    struct statvfs root;
    struct stat node;
    require(geteuid() == WORKLOAD_ID && getegid() == WORKLOAD_ID);
    require(statvfs("/", &root) == 0 && (root.f_flag & ST_RDONLY));
    for (size_t i = 0; i < sizeof denied / sizeof denied[0]; ++i) {
        require(lstat(denied[i], &node) == -1 && errno == ENOENT);
    }

    DIR *devices = opendir("/dev");
    require(devices != NULL);
    unsigned cards = 0;
    for (;;) {
        errno = 0;
        struct dirent *entry = readdir(devices);
        if (!entry) {
            require(errno == 0);
            break;
        }
        const char *name = entry->d_name;
        if (strncmp(name, "nvidia", 6) == 0 && name[6] &&
            strspn(name + 6, "0123456789") == strlen(name + 6)) {
            require(fstatat(dirfd(devices), name, &node, AT_SYMLINK_NOFOLLOW) == 0);
            require(S_ISCHR(node.st_mode));
            ++cards;
        }
    }
    require(closedir(devices) == 0 && cards == 1);

    struct if_nameindex *interfaces = if_nameindex();
    require(interfaces != NULL);
    for (const struct if_nameindex *iface = interfaces; iface->if_index; ++iface) {
        require(iface->if_name && strcmp(iface->if_name, "lo") == 0);
    }
    if_freenameindex(interfaces);
}

static void check_uuid(const CUuuid *uuid)
{
    char observed[41] = "GPU-";
    const char hex[] = "0123456789abcdef";
    size_t pos = 4;
    for (size_t i = 0; i < sizeof uuid->bytes; ++i) {
        if (i == 4 || i == 6 || i == 8 || i == 10) observed[pos++] = '-';
        unsigned char byte = (unsigned char)uuid->bytes[i];
        observed[pos++] = hex[byte >> 4];
        observed[pos++] = hex[byte & 15];
    }
    const char *expected = getenv("POOL_GPU_UUID");
    require(expected && strcmp(expected, observed) == 0);
}

static uint32_t unsigned_arg(const char *arg, uint32_t limit)
{
    require(*arg && strspn(arg, "0123456789") == strlen(arg));
    errno = 0;
    uintmax_t value = strtoumax(arg, NULL, 10);
    require(errno == 0 && value <= limit);
    return (uint32_t)value;
}

static const char *kernel_for(int major, int minor)
{
    if (major == 8 && minor == 9) return "/opt/corekarma/vector-sm89.cubin";
    if (major == 12 && minor == 0) return "/opt/corekarma/vector-sm120.cubin";
    exit(EXIT_FAILURE);
}

static int64_t run(uint32_t count, uint32_t seed, int64_t left, int64_t right)
{
    void *driver = dlopen("libcuda.so.1", RTLD_NOW | RTLD_LOCAL);
    require(driver != NULL);
    LOAD(cuInit);
    LOAD(cuDeviceGetCount);
    LOAD(cuDeviceGet);
    LOAD(cuDeviceGetUuid_v2);
    LOAD(cuDeviceGetAttribute);
    LOAD(cuDevicePrimaryCtxRetain);
    LOAD(cuCtxSetCurrent);
    LOAD(cuModuleLoad);
    LOAD(cuModuleGetFunction);
    LOAD(cuMemAlloc);
    LOAD(cuLaunchKernel);
    LOAD(cuMemcpyDtoH);

    CUDA(cuInit(0));
    int devices;
    CUDA(cuDeviceGetCount(&devices));
    require(devices == 1);
    CUdevice device;
    CUuuid uuid;
    CUDA(cuDeviceGet(&device, 0));
    CUDA(cuDeviceGetUuid_v2(&uuid, device));
    check_uuid(&uuid);
    int major, minor;
    CUDA(cuDeviceGetAttribute(&major, CU_DEVICE_ATTRIBUTE_COMPUTE_CAPABILITY_MAJOR, device));
    CUDA(cuDeviceGetAttribute(&minor, CU_DEVICE_ATTRIBUTE_COMPUTE_CAPABILITY_MINOR, device));

    CUcontext context;
    CUDA(cuDevicePrimaryCtxRetain(&context, device));
    CUDA(cuCtxSetCurrent(context));
    CUmodule module;
    CUfunction vector_add;
    CUDA(cuModuleLoad(&module, kernel_for(major, minor)));
    CUDA(cuModuleGetFunction(&vector_add, module, "vector_add"));

    size_t bytes = count * sizeof(int64_t);
    CUdeviceptr output;
    CUDA(cuMemAlloc(&output, bytes));
    void *args[] = {&output, &count, &left, &right, &seed};
    unsigned blocks = (count + THREADS_PER_BLOCK - 1) / THREADS_PER_BLOCK;
    CUDA(cuLaunchKernel(vector_add, blocks, 1, 1, THREADS_PER_BLOCK, 1, 1, 0, NULL, args, NULL));

    int64_t *values = malloc(bytes);
    require(values != NULL);
    CUDA(cuMemcpyDtoH(values, output, bytes));
    int64_t sum = 0;
    for (uint32_t i = 0; i < count; ++i) {
        int64_t value = values[i];
        // Keep the accumulation defined even if the device returns corrupt data.
        require(value >= -2 * MAX_OFFSET && value <= (int64_t)UINT32_MAX + 2 * (MAX_ELEMENTS + MAX_OFFSET));
        sum += value;
    }
    free(values);
    // This single-use process owns the CUDA context until it exits.
    return sum;
}

int main(int argc, char **argv)
{
    require(argc == 3);
    uint32_t count = unsigned_arg(argv[1], MAX_ELEMENTS);
    uint32_t seed = unsigned_arg(argv[2], UINT32_MAX);
    require(count > 0);
    uint64_t encoded[2];
    require(fread(encoded, sizeof encoded, 1, stdin) == 1);
    require(getc(stdin) == EOF && !ferror(stdin));
    int64_t offsets[2];
    for (size_t i = 0; i < 2; ++i) {
        uint64_t value = le64toh(encoded[i]);
        memcpy(&offsets[i], &value, sizeof value);
        require(offsets[i] >= -MAX_OFFSET && offsets[i] <= MAX_OFFSET);
    }
    check_sandbox();
    int64_t sum = run(count, seed, offsets[0], offsets[1]);
    require(printf("{\"elements\":%" PRIu32 ",\"sum\":%" PRId64 ",\"device\":\"cuda\"}", count, sum) > 0);
    require(fflush(stdout) == 0);
    return EXIT_SUCCESS;
}
