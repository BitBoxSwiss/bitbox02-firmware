// SPDX-License-Identifier: Apache-2.0

#include <limits.h>
#include <src/draw/nema_gfx/lv_draw_nema_gfx.h>
#include <stm32u5xx_hal.h>

#define NEMA_TIMEOUT_MS 100
#define NEMA_CL_ID_MASK 0x00ffffffU

#if LV_USE_NEMA_VG
// Stencil and command storage use the U5G9's extra SRAM bank.
static uint32_t pool[448 * 1024 / sizeof(uint32_t)]
    __attribute__((section(".nema_pool"), aligned(64)));
#else
static uint32_t pool[16 * 1024 / sizeof(uint32_t)] __attribute__((aligned(64)));
#endif
static GPU2D_HandleTypeDef gpu = {.Instance = GPU2D};
static nema_ringbuffer_t ring;
static volatile uint32_t completed_id;
static volatile uint32_t irq_count;
static uint32_t consumed_irq_count;
static volatile bool gpu_error;
static bool gpu_disabled;
static const char* failure_reason;

static void stop_gpu(void)
{
    uint32_t primask = __get_PRIMASK();
    __disable_irq();
    NVIC_DisableIRQ(GPU2D_IRQn);
    NVIC_DisableIRQ(GPU2D_ER_IRQn);
    __HAL_RCC_GPU2D_FORCE_RESET();
    __DSB();
    __set_PRIMASK(primask);
}

static void gpu_failed(const char* reason)
{
    stop_gpu();
    if (!gpu_disabled) {
        gpu_disabled = true;
        failure_reason = reason;
    }
}

// cortex-m-rt uses the PAC interrupt names for its vector table.
void bitbox_gpu2d_irq(void) __asm__("GPU2D");
void bitbox_gpu2d_error_irq(void) __asm__("GPU2D_ER");

void bitbox_gpu2d_irq(void)
{
    HAL_GPU2D_IRQHandler(&gpu);
    __DSB();
}

void bitbox_gpu2d_error_irq(void)
{
    stop_gpu();
    gpu_error = true;
    __SEV();
    __DSB();
}

void HAL_GPU2D_CommandListCpltCallback(GPU2D_HandleTypeDef* handle, uint32_t id)
{
    LV_UNUSED(handle);
    completed_id = id;
    irq_count++;
    __SEV();
}

int32_t nema_sys_init(void)
{
    if (gpu_disabled) {
        return -1;
    }
#if LV_USE_NEMA_VG
    __HAL_RCC_SRAM6_CLK_ENABLE();
    __DSB();
    // The NOLOAD section needs word writes before subword accesses if ECC is enabled.
    for (size_t i = 0; i < sizeof(pool) / sizeof(pool[0]); i++) {
        ((volatile uint32_t*)pool)[i] = 0;
    }
    __DSB();
#endif
    __HAL_RCC_GPU2D_CLK_ENABLE();
    __HAL_RCC_DCACHE2_CLK_ENABLE();
    stop_gpu();
    __HAL_RCC_GPU2D_RELEASE_RESET();
    __DSB();
    gpu_error = false;
    completed_id = 0;
    irq_count = 0;
    consumed_irq_count = 0;
    if (HAL_GPU2D_Init(&gpu) != HAL_OK) {
        gpu_failed("HAL initialization");
        return -1;
    }
    if (tsi_malloc_init_pool_aligned(0, pool, (uintptr_t)pool, sizeof(pool), 1, 8) != 0) {
        gpu_failed("pool initialization");
        return -1;
    }
    NVIC_ClearPendingIRQ(GPU2D_IRQn);
    NVIC_ClearPendingIRQ(GPU2D_ER_IRQn);
    NVIC_SetPriority(GPU2D_IRQn, 7);
    NVIC_SetPriority(GPU2D_ER_IRQn, 7);
    NVIC_EnableIRQ(GPU2D_IRQn);
    NVIC_EnableIRQ(GPU2D_ER_IRQn);
    ring.bo = nema_buffer_create(1024);
    if (gpu_disabled || nema_rb_init(&ring, 1) < 0) {
        gpu_failed("ring initialization");
        return -1;
    }
    return 0;
}

uint32_t nema_reg_read(uint32_t reg)
{
    return gpu_disabled || gpu_error ? 0 : HAL_GPU2D_ReadRegister(&gpu, reg);
}

void nema_reg_write(uint32_t reg, uint32_t value)
{
    if (gpu_disabled || gpu_error) {
        return;
    }
    // Publish command buffers before the GPU can fetch them.
    __DMB();
    HAL_GPU2D_WriteRegister(&gpu, reg, value);
}

static bool check_gpu(void)
{
    if (gpu_disabled) {
        return false;
    }
    if (gpu_error) {
        gpu_failed("GPU2D error interrupt");
        return false;
    }
    return true;
}

static bool check_wait(uint32_t started)
{
    if (!check_gpu()) {
        return false;
    }
    if ((uint32_t)(HAL_GetTick() - started) >= NEMA_TIMEOUT_MS) {
        gpu_failed("completion timeout");
        return false;
    }
    return true;
}

int nema_wait_irq_cl(int id)
{
    uint32_t started = HAL_GetTick();
    // The library wraps command IDs at 24 bits after draining the last submission.
    while (((completed_id - (uint32_t)id) & NEMA_CL_ID_MASK) > (NEMA_CL_ID_MASK >> 1)) {
        if (!check_wait(started)) {
            return -1;
        }
        __WFE();
    }
    __DMB();
    return check_gpu() ? 0 : -1;
}

int nema_wait_irq(void)
{
    uint32_t started = HAL_GetTick();
    while (irq_count == consumed_irq_count) {
        if (!check_wait(started)) {
            return -1;
        }
        __WFE();
    }
    consumed_irq_count = irq_count;
    __DMB();
    return check_gpu() ? 0 : -1;
}

int nema_wait_irq_brk(int id)
{
    LV_UNUSED(id);
    uint32_t started = HAL_GetTick();
    while (nema_reg_read(GPU2D_BREAKPOINT) == 0) {
        if (!check_wait(started)) {
            return -1;
        }
        __WFE();
    }
    __DMB();
    return check_gpu() ? 0 : -1;
}

void* nema_host_malloc(size_t size)
{
    if (gpu_disabled) {
        return NULL;
    }
    if (size > INT_MAX) {
        gpu_failed("allocation size");
        return NULL;
    }
    void* ptr = tsi_malloc((int)size);
    if (ptr == NULL) {
        gpu_failed("pool exhausted");
    }
    return ptr;
}

void nema_host_free(void* ptr)
{
    tsi_free(ptr);
}

nema_buffer_t nema_buffer_create(int size)
{
    if (size <= 0) {
        gpu_failed("buffer size");
        return (nema_buffer_t){.fd = -1};
    }
    void* ptr = nema_host_malloc((size_t)size);
    if (ptr == NULL) {
        return (nema_buffer_t){.fd = -1};
    }
    return (nema_buffer_t){.base_virt = ptr, .base_phys = (uintptr_t)ptr, .size = size};
}

nema_buffer_t nema_buffer_create_pool(int id, int size)
{
    LV_UNUSED(id);
    return nema_buffer_create(size);
}

void* nema_buffer_map(nema_buffer_t* buffer)
{
    return buffer->base_virt;
}

void nema_buffer_unmap(nema_buffer_t* buffer)
{
    LV_UNUSED(buffer);
}

void nema_buffer_destroy(nema_buffer_t* buffer)
{
    if (buffer->fd != -1) {
        nema_host_free(buffer->base_virt);
        *buffer = (nema_buffer_t){.fd = -1};
    }
}

uintptr_t nema_buffer_phys(nema_buffer_t* buffer)
{
    return buffer->base_phys;
}

void nema_buffer_flush(nema_buffer_t* buffer)
{
    LV_UNUSED(buffer);
    __DMB();
}

// LVGL and the allocator run only on the main thread; IRQs only report completion.
int nema_mutex_lock(int id)
{
    LV_UNUSED(id);
    return 0;
}

int nema_mutex_unlock(int id)
{
    LV_UNUSED(id);
    return 0;
}

void bitbox_nema_log_failure(void)
{
    if (failure_reason != NULL) {
        LV_LOG_ERROR("GPU disabled (%s); using software", failure_reason);
        failure_reason = NULL;
    }
}

static bool has_error(void)
{
    return !check_gpu();
}

void bitbox_nema_configure(void)
{
    const lv_draw_nema_gfx_platform_t platform = {
        .has_error_cb = has_error,
        .stop_cb = gpu_failed,
    };
    lv_draw_nema_gfx_set_platform(&platform);
}
