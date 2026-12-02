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
static bool frame_failed;
static volatile bool registers_accessible;
static lv_draw_nema_gfx_unit_t* active_unit;
static lv_draw_task_t* active_task;
static const char* active_phase = "initialization";
static const char* wait_kind;
static uint32_t wait_started;
static uint32_t wait_id;
static uint32_t last_reg;
static uint32_t last_value;
static uint32_t register_writes;
static uint32_t allocation_count;
static uint32_t free_count;
static size_t last_allocation;
static uint32_t gfx_error;
static uint32_t vg_error;

typedef struct {
    nema_buffer_t buffer;
    int offset;
    int submission;
    int size;
    uint32_t flags;
    unsigned first_word;
    unsigned word_count;
    uint32_t words[16];
} command_snapshot_t;

static struct {
    bool captured;
    bool registers_valid;
    uint32_t tick;
    uint32_t completed;
    uint32_t interrupts;
    uint32_t consumed;
    uint32_t primask;
    uint32_t basepri;
    uint32_t ipsr;
    uint32_t irq_enabled;
    uint32_t irq_pending;
    uint32_t irq_active;
    uint32_t itctrl;
    uint32_t clid;
    uint32_t breakpoint;
    uint32_t sys_interrupt;
    uint32_t cache_cr;
    uint32_t cache_sr;
    const char* wait;
    uint32_t wait_ms;
    uint32_t waited_id;
    const char* reason;
    uint32_t detail;
    const char* phase;
    uint32_t hal_state;
    uint32_t hal_error;
    uint32_t gfx_error;
    uint32_t vg_error;
    uint32_t last_reg;
    uint32_t last_value;
    uint32_t register_writes;
    uint32_t allocations;
    uint32_t frees;
    size_t last_allocation;
    bool task_valid;
    lv_draw_task_t task;
    lv_area_t layer_area;
    lv_draw_buf_t draw_buffer;
    char drawing[192];
    command_snapshot_t cl;
    command_snapshot_t ring;
    unsigned log_line;
    unsigned error_index;
} failure;

static void capture_drawing(void);

static void stop_gpu(void)
{
    NVIC_DisableIRQ(GPU2D_IRQn);
    NVIC_DisableIRQ(GPU2D_ER_IRQn);
    __HAL_RCC_GPU2D_FORCE_RESET();
    registers_accessible = false;
    __DSB();
}

static void capture_and_stop_gpu(void)
{
    uint32_t primask = __get_PRIMASK();
    __disable_irq();
    if (!failure.captured) {
        failure.tick = HAL_GetTick();
        failure.completed = completed_id;
        failure.interrupts = irq_count;
        failure.consumed = consumed_irq_count;
        failure.primask = primask;
        failure.basepri = __get_BASEPRI();
        failure.ipsr = __get_IPSR();
        failure.irq_enabled =
            NVIC_GetEnableIRQ(GPU2D_IRQn) | (NVIC_GetEnableIRQ(GPU2D_ER_IRQn) << 1);
        failure.irq_pending =
            NVIC_GetPendingIRQ(GPU2D_IRQn) | (NVIC_GetPendingIRQ(GPU2D_ER_IRQn) << 1);
        failure.irq_active = NVIC_GetActive(GPU2D_IRQn) | (NVIC_GetActive(GPU2D_ER_IRQn) << 1);
        failure.wait = wait_kind != NULL ? wait_kind : "none";
        failure.wait_ms = wait_kind != NULL ? failure.tick - wait_started : 0;
        failure.waited_id = wait_kind != NULL ? wait_id : 0;
        failure.registers_valid = registers_accessible;
        if (failure.registers_valid) {
            failure.itctrl = HAL_GPU2D_ReadRegister(&gpu, GPU2D_ITCTRL);
            failure.clid = HAL_GPU2D_ReadRegister(&gpu, GPU2D_CLID);
            failure.breakpoint = HAL_GPU2D_ReadRegister(&gpu, GPU2D_BREAKPOINT);
            failure.sys_interrupt = HAL_GPU2D_ReadRegister(&gpu, GPU2D_SYS_INTERRUPT);
            failure.cache_cr = DCACHE2->CR;
            failure.cache_sr = DCACHE2->SR;
        }
        failure.captured = true;
    }
    stop_gpu();
    __set_PRIMASK(primask);
}

static void gpu_failed(const char* reason, uint32_t detail)
{
    capture_and_stop_gpu();
    if (!gpu_disabled) {
        gpu_disabled = true;
        frame_failed = true;
        failure.reason = reason;
        failure.detail = detail;
        failure.phase = active_phase;
        failure.hal_state = gpu.State;
        failure.hal_error = gpu.ErrorCode;
        failure.gfx_error = gfx_error;
        failure.vg_error = vg_error;
        failure.last_reg = last_reg;
        failure.last_value = last_value;
        failure.register_writes = register_writes;
        failure.allocations = allocation_count;
        failure.frees = free_count;
        failure.last_allocation = last_allocation;
        capture_drawing();
    }
}

bool bitbox_nema_frame_failed(void)
{
    if (gpu_error && !gpu_disabled) {
        gpu_failed("GPU2D error interrupt", completed_id);
    }
    return frame_failed;
}

void bitbox_nema_frame_recovered(void)
{
    frame_failed = false;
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
    // Preserve the hardware evidence before reset; logging runs on the main thread.
    capture_and_stop_gpu();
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
    registers_accessible = true;
    gpu_error = false;
    completed_id = 0;
    irq_count = 0;
    consumed_irq_count = 0;
    if (HAL_GPU2D_Init(&gpu) != HAL_OK) {
        gpu_failed("HAL initialization", gpu.ErrorCode);
        return -1;
    }
    if (tsi_malloc_init_pool_aligned(0, pool, (uintptr_t)pool, sizeof(pool), 1, 8) != 0) {
        gpu_failed("pool initialization", sizeof(pool));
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
        gpu_failed("ring initialization", 0);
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
    last_reg = reg;
    last_value = value;
    register_writes++;
    __DMB();
    HAL_GPU2D_WriteRegister(&gpu, reg, value);
}

static bool check_gpu(uint32_t id)
{
    if (gpu_disabled) {
        return false;
    }
    if (gpu_error) {
        gpu_failed("GPU2D error interrupt", id);
        return false;
    }
    return true;
}

static bool check_wait(uint32_t started, uint32_t id)
{
    if (!check_gpu(id)) {
        return false;
    }
    if ((uint32_t)(HAL_GetTick() - started) >= NEMA_TIMEOUT_MS) {
        gpu_failed("completion timeout", id);
        return false;
    }
    return true;
}

int nema_wait_irq_cl(int id)
{
    uint32_t started = HAL_GetTick();
    wait_started = started;
    wait_id = (uint32_t)id;
    wait_kind = "command list";
    // The library wraps command IDs at 24 bits after draining the last submission.
    while (((completed_id - (uint32_t)id) & NEMA_CL_ID_MASK) > (NEMA_CL_ID_MASK >> 1)) {
        if (!check_wait(started, (uint32_t)id)) {
            wait_kind = NULL;
            return -1;
        }
        __WFE();
    }
    __DMB();
    int result = check_gpu((uint32_t)id) ? 0 : -1;
    wait_kind = NULL;
    return result;
}

int nema_wait_irq(void)
{
    uint32_t started = HAL_GetTick();
    wait_started = started;
    wait_id = 0;
    wait_kind = "interrupt";
    while (irq_count == consumed_irq_count) {
        if (!check_wait(started, 0)) {
            wait_kind = NULL;
            return -1;
        }
        __WFE();
    }
    consumed_irq_count = irq_count;
    __DMB();
    int result = check_gpu(0) ? 0 : -1;
    wait_kind = NULL;
    return result;
}

int nema_wait_irq_brk(int id)
{
    uint32_t started = HAL_GetTick();
    wait_started = started;
    wait_id = (uint32_t)id;
    wait_kind = "breakpoint";
    while (nema_reg_read(GPU2D_BREAKPOINT) == 0) {
        if (!check_wait(started, (uint32_t)id)) {
            wait_kind = NULL;
            return -1;
        }
        __WFE();
    }
    __DMB();
    int result = check_gpu((uint32_t)id) ? 0 : -1;
    wait_kind = NULL;
    return result;
}

void* nema_host_malloc(size_t size)
{
    if (gpu_disabled) {
        return NULL;
    }
    last_allocation = size;
    allocation_count++;
    if (size > INT_MAX) {
        gpu_failed("allocation size", size);
        return NULL;
    }
    void* ptr = tsi_malloc((int)size);
    if (ptr == NULL) {
        gpu_failed("pool exhausted", size);
    }
    return ptr;
}

void nema_host_free(void* ptr)
{
    if (ptr != NULL) {
        free_count++;
    }
    tsi_free(ptr);
}

nema_buffer_t nema_buffer_create(int size)
{
    if (size <= 0) {
        gpu_failed("buffer size", (uint32_t)size);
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

static lv_draw_task_t* get_nema_task(lv_layer_t* layer, lv_draw_task_t* previous, uint8_t unit_id)
{
    active_task = lv_draw_get_available_task(layer, previous, unit_id);
    return active_task;
}

#define lv_draw_get_available_task get_nema_task
#define lv_draw_nema_gfx_init stock_nema_gfx_init
#include <src/draw/nema_gfx/lv_draw_nema_gfx.c>
#undef lv_draw_nema_gfx_init
#undef lv_draw_get_available_task

#if LV_USE_OS != LV_OS_NONE
    #error "NemaGFX recovery requires synchronous drawing"
#endif

static void capture_commands(command_snapshot_t* snapshot, nema_buffer_t buffer, int offset)
{
    snapshot->buffer = buffer;
    snapshot->offset = offset;
    uintptr_t address = (uintptr_t)buffer.base_virt;
    uintptr_t start = (uintptr_t)pool;
    if (address < start || address - start >= sizeof(pool) || buffer.size <= 0 ||
        (size_t)buffer.size > sizeof(pool) - (address - start) || offset < 0 ||
        offset > buffer.size / (int)sizeof(uint32_t)) {
        return;
    }
    snapshot->word_count = LV_MIN((unsigned)offset, sizeof(snapshot->words) / sizeof(uint32_t));
    snapshot->first_word = (unsigned)offset - snapshot->word_count;
    lv_memcpy(
        snapshot->words,
        (const uint8_t*)buffer.base_virt + snapshot->first_word * sizeof(uint32_t),
        snapshot->word_count * sizeof(uint32_t));
}

static void capture_drawing(void)
{
    capture_commands(&failure.ring, ring.bo, ring.offset);
    failure.ring.submission = ring.last_submission_id;
    if (active_unit != NULL) {
        capture_commands(&failure.cl, active_unit->cl.bo, active_unit->cl.offset);
        failure.cl.submission = active_unit->cl.submission_id;
        failure.cl.size = active_unit->cl.size;
        failure.cl.flags = active_unit->cl.flags;
    }
    const lv_draw_task_t* task = active_task;
    if (active_unit != NULL && active_unit->task_act != NULL) {
        task = active_unit->task_act;
    }
    if (task == NULL) {
        return;
    }
    failure.task_valid = true;
    failure.task = *task;
    if (task->target_layer != NULL) {
        failure.layer_area = task->target_layer->buf_area;
        if (task->target_layer->draw_buf != NULL) {
            failure.draw_buffer = *task->target_layer->draw_buf;
        }
    }
    if (task->draw_dsc == NULL) {
        return;
    }
    switch (task->type) {
    case LV_DRAW_TASK_TYPE_FILL: {
        const lv_draw_fill_dsc_t* fill = task->draw_dsc;
        lv_snprintf(
            failure.drawing,
            sizeof(failure.drawing),
            "fill radius=%ld opacity=%u color=%06lx gradient_dir=%u stops=%u",
            (long)fill->radius,
            fill->opa,
            (unsigned long)lv_color_to_u32(fill->color),
            fill->grad.dir,
            fill->grad.stops_count);
        break;
    }
    case LV_DRAW_TASK_TYPE_IMAGE:
    case LV_DRAW_TASK_TYPE_LAYER: {
        const lv_draw_image_dsc_t* img = task->draw_dsc;
        lv_snprintf(
            failure.drawing,
            sizeof(failure.drawing),
            "image src=%p %ux%u cf=%u stride=%u rotation=%ld scale=%ld,%ld opacity=%u blend=%u",
            img->src,
            img->header.w,
            img->header.h,
            img->header.cf,
            img->header.stride,
            (long)img->rotation,
            (long)img->scale_x,
            (long)img->scale_y,
            img->opa,
            img->blend_mode);
        break;
    }
    case LV_DRAW_TASK_TYPE_LABEL: {
        const lv_draw_label_dsc_t* label = task->draw_dsc;
        lv_snprintf(
            failure.drawing,
            sizeof(failure.drawing),
            "label font=%p size=%ld,%ld rotation=%ld opacity=%u",
            (const void*)label->font,
            (long)label->text_size.x,
            (long)label->text_size.y,
            (long)label->rotation,
            label->opa);
        break;
    }
    default:
        break;
    }
}

static void log_command_buffer(const char* name, const command_snapshot_t* snapshot)
{
    LV_LOG_ERROR(
        "GPU %s: virtual=%p physical=%08lx bytes=%d offset_words=%d id=%ld size=%d flags=%08lx "
        "tail=%u+%u",
        name,
        snapshot->buffer.base_virt,
        (unsigned long)snapshot->buffer.base_phys,
        snapshot->buffer.size,
        snapshot->offset,
        (long)snapshot->submission,
        snapshot->size,
        (unsigned long)snapshot->flags,
        snapshot->first_word,
        snapshot->word_count);
}

static bool log_library_error(void)
{
    static const struct {
        uint32_t mask;
        const char* name;
        bool vg;
    } errors[] = {
#define GFX_ERROR(code) {code, #code, false}
#define VG_ERROR(code) {code, #code, true}
        GFX_ERROR(NEMA_ERR_SYS_INIT_FAILURE),
        GFX_ERROR(NEMA_ERR_GPU_ABSENT),
        GFX_ERROR(NEMA_ERR_RB_INIT_FAILURE),
        GFX_ERROR(NEMA_ERR_NON_EXPANDABLE_CL_FULL),
        GFX_ERROR(NEMA_ERR_CL_EXPANSION),
        GFX_ERROR(NEMA_ERR_OUT_OF_GFX_MEMORY),
        GFX_ERROR(NEMA_ERR_OUT_OF_HOST_MEMORY),
        GFX_ERROR(NEMA_ERR_NO_BOUND_CL),
        GFX_ERROR(NEMA_ERR_NO_BOUND_FONT),
        GFX_ERROR(NEMA_ERR_GFX_MEMORY_INIT),
        GFX_ERROR(NEMA_ERR_DRIVER_FAILURE),
        GFX_ERROR(NEMA_ERR_MUTEX_INIT),
        GFX_ERROR(NEMA_ERR_INVALID_BO),
        GFX_ERROR(NEMA_ERR_INVALID_CL),
        GFX_ERROR(NEMA_ERR_INVALID_CL_ALIGMENT),
        GFX_ERROR(NEMA_ERR_NO_INIT),
#if LV_USE_NEMA_VG
        VG_ERROR(NEMA_VG_ERR_BAD_HANDLE),
        VG_ERROR(NEMA_VG_ERR_BAD_BUFFER),
        VG_ERROR(NEMA_VG_ERR_INVALID_FILL_RULE),
        VG_ERROR(NEMA_VG_ERR_INVALID_PAINT_TYPE),
        VG_ERROR(NEMA_VG_ERR_INVALID_VERTEX_DATA),
        VG_ERROR(NEMA_VG_ERR_NO_RADIAL_ENABLED),
        VG_ERROR(NEMA_VG_ERR_NO_BOUND_CL),
        VG_ERROR(NEMA_VG_ERR_INVALID_ARGUMENTS),
        VG_ERROR(NEMA_VG_ERR_INVALID_ARC_DATA),
        VG_ERROR(NEMA_VG_ERR_CL_FULL),
        VG_ERROR(NEMA_VG_ERR_DRAW_OUT_OF_BOUNDS),
        VG_ERROR(NEMA_VG_ERR_INVALID_MASKING_OBJ),
        VG_ERROR(NEMA_VG_ERR_INVALID_MASKING_FORMAT),
        VG_ERROR(NEMA_VG_ERR_INVALID_LUT_IDX_FORMAT),
        VG_ERROR(NEMA_VG_ERR_COORDS_OUT_OF_RANGE),
        VG_ERROR(NEMA_VG_ERR_EMPTY_TSVG),
        VG_ERROR(NEMA_VG_ERR_NO_BOUND_FONT),
        VG_ERROR(NEMA_VG_ERR_UNSUPPORTED_FONT),
        VG_ERROR(NEMA_VG_ERR_NON_INVERTIBLE_MATRIX),
        VG_ERROR(NEMA_VG_ERR_INVALID_GRAD_STOPS),
        VG_ERROR(NEMA_VG_ERR_NO_INIT),
        VG_ERROR(NEMA_VG_ERR_INVALID_STROKE_WIDTH),
        VG_ERROR(NEMA_VG_ERR_INVALID_OPACITY),
        VG_ERROR(NEMA_VG_ERR_INVALID_CAP_STYLE),
        VG_ERROR(NEMA_VG_ERR_INVALID_JOIN_STYLE),
        VG_ERROR(NEMA_VG_ERR_INVALID_STENCIL_SIZE),
#endif
#undef GFX_ERROR
#undef VG_ERROR
    };
    while (failure.error_index < sizeof(errors) / sizeof(errors[0])) {
        unsigned index = failure.error_index++;
        uint32_t flags = errors[index].vg ? failure.vg_error : failure.gfx_error;
        if ((flags & errors[index].mask) != 0) {
            LV_LOG_ERROR("GPU library error: %s", errors[index].name);
            return true;
        }
    }
    return false;
}

static const char* task_name(lv_draw_task_type_t type)
{
    static const char* const names[] = {
        "none",
        "fill",
        "border",
        "shadow",
        "letter",
        "label",
        "image",
        "layer",
        "line",
        "arc",
        "triangle",
        "mask rectangle",
        "mask bitmap",
        "blur",
    };
    return (unsigned)type < sizeof(names) / sizeof(names[0]) ? names[type] : "unknown";
}

void bitbox_nema_log_failure(void)
{
    if (!gpu_disabled || failure.log_line >= 22) {
        return;
    }
    if (failure.log_line == 0) {
        // These getters clear flags; wait until the failing library call has returned.
        failure.gfx_error |= gfx_error | nema_get_error();
#if LV_USE_NEMA_VG
        failure.vg_error |= vg_error | nema_vg_get_error();
#endif
    }
    if (failure.log_line == 21 && log_library_error()) {
        return;
    }
    // One bounded line per refresh lets the nonblocking 1 KiB RTT buffer drain.
    unsigned line = failure.log_line++;
    switch (line) {
    case 0:
        LV_LOG_ERROR(
            "NemaGFX disabled: %s detail=%08lx phase=%s tick=%lu VG=%u; using software rendering",
            failure.reason,
            (unsigned long)failure.detail,
            failure.phase,
            (unsigned long)failure.tick,
            LV_USE_NEMA_VG);
        break;
    case 1:
        LV_LOG_ERROR(
            "GPU wait: kind=%s id=%08lx elapsed_ms=%lu timeout_ms=%u completed=%08lx IRQs=%lu "
            "consumed=%lu",
            failure.wait,
            (unsigned long)failure.waited_id,
            (unsigned long)failure.wait_ms,
            NEMA_TIMEOUT_MS,
            (unsigned long)failure.completed,
            (unsigned long)failure.interrupts,
            (unsigned long)failure.consumed);
        break;
    case 2:
        LV_LOG_ERROR(
            "GPU IRQ: PRIMASK=%lx BASEPRI=%lx IPSR=%lu enabled=%lx pending=%lx active=%lx "
            "(bit0=GPU2D bit1=GPU2D_ER)",
            (unsigned long)failure.primask,
            (unsigned long)failure.basepri,
            (unsigned long)failure.ipsr,
            (unsigned long)failure.irq_enabled,
            (unsigned long)failure.irq_pending,
            (unsigned long)failure.irq_active);
        break;
    case 3:
        LV_LOG_ERROR(
            "GPU registers before reset: valid=%u ITCTRL=%08lx CLID=%08lx BREAKPOINT=%08lx "
            "SYS_INTERRUPT=%08lx",
            failure.registers_valid,
            (unsigned long)failure.itctrl,
            (unsigned long)failure.clid,
            (unsigned long)failure.breakpoint,
            (unsigned long)failure.sys_interrupt);
        break;
    case 4:
        LV_LOG_ERROR(
            "GPU errors: HAL_state=%lu HAL_error=%08lx NemaGFX=%08lx NemaVG=%08lx DCACHE2_CR=%08lx "
            "SR=%08lx",
            (unsigned long)failure.hal_state,
            (unsigned long)failure.hal_error,
            (unsigned long)failure.gfx_error,
            (unsigned long)failure.vg_error,
            (unsigned long)failure.cache_cr,
            (unsigned long)failure.cache_sr);
        break;
    case 5:
        LV_LOG_ERROR(
            "GPU writes=%lu last_register=%03lx last_value=%08lx pool=%p bytes=%u "
            "allocation_attempts=%lu frees=%lu last_request=%lu",
            (unsigned long)failure.register_writes,
            (unsigned long)failure.last_reg,
            (unsigned long)failure.last_value,
            (void*)pool,
            (unsigned)sizeof(pool),
            (unsigned long)failure.allocations,
            (unsigned long)failure.frees,
            (unsigned long)failure.last_allocation);
        break;
    case 6:
        log_command_buffer("command list", &failure.cl);
        break;
    case 7:
        log_command_buffer("ring", &failure.ring);
        break;
    case 8:
        LV_LOG_ERROR(
            "GPU task: valid=%u type=%s(%u) state=%d unit=%u opacity=%u descriptor=%p layer=%p",
            failure.task_valid,
            task_name(failure.task.type),
            failure.task.type,
            failure.task.state,
            failure.task.preferred_draw_unit_id,
            failure.task.opa,
            failure.task.draw_dsc,
            (void*)failure.task.target_layer);
        break;
    case 9:
        LV_LOG_ERROR(
            "GPU area=(%ld,%ld)-(%ld,%ld) real=(%ld,%ld)-(%ld,%ld)",
            (long)failure.task.area.x1,
            (long)failure.task.area.y1,
            (long)failure.task.area.x2,
            (long)failure.task.area.y2,
            (long)failure.task._real_area.x1,
            (long)failure.task._real_area.y1,
            (long)failure.task._real_area.x2,
            (long)failure.task._real_area.y2);
        break;
    case 10:
        LV_LOG_ERROR(
            "GPU clip=(%ld,%ld)-(%ld,%ld) layer=(%ld,%ld)-(%ld,%ld)",
            (long)failure.task.clip_area.x1,
            (long)failure.task.clip_area.y1,
            (long)failure.task.clip_area.x2,
            (long)failure.task.clip_area.y2,
            (long)failure.layer_area.x1,
            (long)failure.layer_area.y1,
            (long)failure.layer_area.x2,
            (long)failure.layer_area.y2);
        break;
    case 11:
        LV_LOG_ERROR(
            "GPU destination: data=%p bytes=%lu %ux%u stride=%u cf=%u flags=%08x",
            (void*)failure.draw_buffer.data,
            (unsigned long)failure.draw_buffer.data_size,
            failure.draw_buffer.header.w,
            failure.draw_buffer.header.h,
            failure.draw_buffer.header.stride,
            failure.draw_buffer.header.cf,
            failure.draw_buffer.header.flags);
        break;
    case 12:
        LV_LOG_ERROR("GPU drawing: %s", failure.drawing);
        break;
    case 21:
        LV_LOG_ERROR("GPU snapshot end; NemaGFX remains disabled until reboot");
        break;
    default: {
        unsigned word = (line - 13) % 4 * 4;
        const command_snapshot_t* snapshot = line < 17 ? &failure.cl : &failure.ring;
        if (line < 21 && word < snapshot->word_count) {
            LV_LOG_ERROR(
                "GPU %s words[%u..] count=%u: %08lx %08lx %08lx %08lx",
                line < 17 ? "CL" : "ring",
                snapshot->first_word + word,
                LV_MIN(4U, snapshot->word_count - word),
                (unsigned long)snapshot->words[word],
                (unsigned long)snapshot->words[word + 1],
                (unsigned long)snapshot->words[word + 2],
                (unsigned long)snapshot->words[word + 3]);
        }
        break;
    }
    }
}

static void check_library_error(void)
{
    if (!check_gpu(completed_id)) {
        return;
    }
    gfx_error = nema_get_error();
#if LV_USE_NEMA_VG
    vg_error = nema_vg_get_error();
#endif
    if (gfx_error != NEMA_ERR_NO_ERROR) {
        gpu_failed("NemaGFX library", gfx_error);
    }
#if LV_USE_NEMA_VG
    if (vg_error != NEMA_VG_ERR_NO_ERROR) {
        gpu_failed("NemaVG library", vg_error);
    }
#endif
}

static int32_t recoverable_evaluate(lv_draw_unit_t* unit, lv_draw_task_t* task)
{
    if (gpu_disabled) {
        return 0;
    }
    active_unit = (lv_draw_nema_gfx_unit_t*)unit;
    active_task = task;
    active_phase = "evaluate";
    int32_t result = nema_gfx_evaluate(unit, task);
    check_library_error();
    active_task = NULL;
    active_phase = "idle";
    return result;
}

static int32_t recoverable_dispatch(lv_draw_unit_t* unit, lv_layer_t* layer)
{
    int32_t result = LV_DRAW_UNIT_IDLE;
    if (!gpu_disabled) {
        active_unit = (lv_draw_nema_gfx_unit_t*)unit;
        active_task = NULL;
        active_phase = "dispatch";
        result = nema_gfx_dispatch(unit, layer);
        check_library_error();
        active_task = NULL;
        active_phase = "idle";
    }
    if (gpu_disabled) {
        for (lv_draw_task_t* task = layer->draw_task_head; task != NULL; task = task->next) {
            if (task->preferred_draw_unit_id == DRAW_UNIT_ID_NEMA_GFX &&
                task->state == LV_DRAW_TASK_STATE_WAITING) {
                task->state = LV_DRAW_TASK_STATE_FAILED;
                result = 1;
            }
        }
        lv_draw_dispatch_request();
    }
    return result;
}

static int32_t recoverable_wait(lv_draw_unit_t* unit)
{
    if (!gpu_disabled) {
        active_unit = (lv_draw_nema_gfx_unit_t*)unit;
        active_phase = "wait";
        nema_gfx_wait_for_finish(unit);
        check_library_error();
        active_phase = "idle";
    }
    return 1;
}

static int32_t recoverable_delete(lv_draw_unit_t* unit)
{
    // A failed GPU's pool stays quarantined until reboot.
    active_unit = NULL;
    active_task = NULL;
    return gpu_disabled ? 0 : nema_gfx_delete(unit);
}

void lv_draw_nema_gfx_init(void)
{
    lv_draw_nema_gfx_unit_t* unit = lv_draw_create_unit(sizeof(*unit));
    active_unit = unit;
    unit->base_unit.dispatch_cb = recoverable_dispatch;
    unit->base_unit.evaluate_cb = recoverable_evaluate;
    unit->base_unit.wait_for_finish_cb = recoverable_wait;
    unit->base_unit.delete_cb = recoverable_delete;
    unit->base_unit.name = "NEMA_GFX";
    if (gpu_disabled) {
        return;
    }
    if (nema_init() != 0 || gpu_disabled) {
        gfx_error |= nema_get_error();
        gpu_failed("NemaGFX initialization", gfx_error);
        return;
    }
    lv_draw_buf_nema_gfx_init_handlers();
#if LV_USE_NEMA_VG
    nema_vg_init(LV_NEMA_GFX_MAX_RESX, LV_NEMA_GFX_MAX_RESY);
    check_library_error();
    if (gpu_disabled) {
        return;
    }
    unit->paint = nema_vg_paint_create();
    unit->gradient = nema_vg_grad_create();
    unit->path = nema_vg_path_create();
    check_library_error();
    if (gpu_disabled || unit->paint == NULL || unit->gradient == NULL || unit->path == NULL) {
        gpu_failed("NemaVG buffers", 0);
        return;
    }
    lv_draw_nema_gfx_label_init(&unit->base_unit);
#endif
    unit->cl = nema_cl_create();
    check_library_error();
    if (gpu_disabled || unit->cl.bo.base_virt == NULL) {
        gpu_failed("command list allocation", 0);
        return;
    }
    nema_cl_bind_circular(&unit->cl);
    active_phase = "idle";
}
