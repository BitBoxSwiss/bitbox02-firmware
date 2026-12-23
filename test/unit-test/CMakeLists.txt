# SPDX-License-Identifier: Apache-2.0

# No linker for Mach-O supports the linker argument `--wrap`. Since we use
# that, unit tests will never work on macos. Use linux/arm64 in docker instead.

# We use FindPkgConfig instead of FindPackage because it finds libraries in
# both linux and macos
find_package(PkgConfig REQUIRED)

set(CMAKE_C_FLAGS "${CMAKE_C_FLAGS} -Wno-unused-parameter -Wno-missing-prototypes -Wno-missing-declarations -Wno-implicit-function-declaration -Wno-bad-function-cast")

if(${CMAKE_SYSTEM_NAME} MATCHES "Darwin")
  message("No linker for Mach-O supports --wrap, will not generate unit-tests")
else()
  pkg_check_modules(CMOCKA REQUIRED cmocka)
  add_library(mocks STATIC EXCLUDE_FROM_ALL
      framework/src/mock_gestures.c
      framework/src/mock_screen_stack.c
      framework/src/mock_qtouch.c
  )
  target_link_libraries(mocks PUBLIC c-unit-tests_rust_c ${CMOCKA_LDFLAGS})
  target_include_directories(mocks
      PUBLIC
      ${CMAKE_CURRENT_SOURCE_DIR}/framework/include
      ${CMOCKA_INCLUDE_DIRS}
  )

  #-----------------------------------------------------------------------------
  # Tests

  set(TEST_LIST
     bootdata
     "-Wl,--wrap=pukcc_sha256_compute,--wrap=nvmctrl_read,--wrap=nvmctrl_read_block_checked,--wrap=nvmctrl_write_block"
     bootdata_dev
     "-Wl,--wrap=pukcc_sha256_compute,--wrap=nvmctrl_read,--wrap=nvmctrl_read_block_checked,--wrap=nvmctrl_write_block"
     nvmctrl
     ""
     atecc
     "-Wl,--gc-sections"
     bootloader_format
     ""
     cleanup
     "-Wl,--wrap=util_cleanup_32"
     da14531_handler
     "-Wl,--wrap=confirm_create,--wrap=rust_async_usb_is_idle,--wrap=rust_workflow_u2f_is_active"
     da14531_protocol
     "-Wl,--wrap=memory_spi_get_active_ble_firmware"
     gestures
     ""
     hww
     "-Wl,--wrap=rust_workflow_u2f_is_active,--wrap=rust_hww_reset_session,--wrap=rust_async_usb_cancel,--wrap=rust_async_usb_copy_response"
     u2f_state
     "-Wl,--wrap=rust_async_usb_is_idle,--wrap=rust_workflow_u2f_is_active,--wrap=rust_workflow_unlock_poll,--wrap=memory_is_initialized,--wrap=u2f_app_confirm_retry,--wrap=rust_keystore_get_u2f_seed,--wrap=rust_p256_sign"
     random
     "-Wl,--wrap=rand,--wrap=rust_sha256"
     oled
     "-Wl,--wrap=memory_get_screen_type"
     screen_process
     "-Wl,--wrap=screen_saver_get,--wrap=screen_saver_process,--wrap=waiting_create"
     sbrk
     ""
     ui_components
     ""
     lockscreen
     ""
     ui_util
     ""
     ui_component_gestures
     ""
     memory
     "-Wl,--wrap=memory_read_chunk_fake,--wrap=memory_write_chunk_fake,--wrap=rust_noise_generate_static_private_key,--wrap=memory_read_shared_bootdata_fake,--wrap=memory_write_to_address_fake,--wrap=random_32_bytes_mcu"
     bitbox02_smarteeprom
     "-Wl,--wrap=smarteeprom_write,--wrap=memory_read_chunk_fake,--wrap=memory_write_chunk_fake,--wrap=AbortAutoenter"
     optiga_crypt
     ""
     optiga_event
     ""
     stage0_sigcheck
     "-Wl,--wrap=pukcc_ecdsa_verify,--wrap=sha_sync_sha256_start,--wrap=sha_sync_sha256_update,--wrap=sha_sync_sha256_finish"
     stage0_sigcheck_dev
     "-Wl,--wrap=pukcc_ecdsa_verify,--wrap=sha_sync_sha256_start,--wrap=sha_sync_sha256_update,--wrap=sha_sync_sha256_finish"
     stage0_sigcheck_upgrade_dev
     "-Wl,--wrap=pukcc_ecdsa_verify,--wrap=sha_sync_sha256_start,--wrap=sha_sync_sha256_update,--wrap=sha_sync_sha256_finish"
     stage0_flash
     ""
     stage0_install
     ""
     stage0_descriptor
     ""
     bootloader_upgrade_check
     ""
     util
     ""
     ugui
     "-Wl,--wrap=Abort"
  )

  list(LENGTH TEST_LIST TEST_LIST_LEN)
  math(EXPR TEST_LIST_LEN ${TEST_LIST_LEN}-1)
  foreach(I RANGE 0 ${TEST_LIST_LEN} 2)
    math(EXPR I2 ${I}+1)
    list(GET TEST_LIST ${I} TEST_NAME)
    list(GET TEST_LIST ${I2} TEST_LINK_ARGS)
    set(EXE test_${TEST_NAME})
    if(TEST_NAME STREQUAL "bootdata_dev")
      add_executable(${EXE} test_bootdata.c)
    elseif(TEST_NAME MATCHES "^stage0_sigcheck")
      add_executable(${EXE} test_stage0_sigcheck.c)
    else()
      add_executable(${EXE} test_${TEST_NAME}.c)
    endif()
    # asan must be first library in linking order
    target_link_libraries(${EXE} PRIVATE
      $<$<BOOL:${SANITIZE_ADDRESS}>:-fsanitize=address>
      $<$<BOOL:${SANITIZE_UNDEFINED}>:-fsanitize=undefined>
      -Wl,--start-group
      c-unit-tests_rust_c
      mocks
      -Wl,--end-group
      ${TEST_LINK_ARGS}
    )
    target_include_directories(${EXE} PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}
    )
    if(TEST_NAME STREQUAL "oled")
      target_sources(${EXE} PRIVATE
          ${CMAKE_SOURCE_DIR}/src/ui/oled/oled.c
          ${CMAKE_SOURCE_DIR}/src/ui/oled/oled_spi.c
          ${CMAKE_SOURCE_DIR}/src/ui/oled/sh1107.c
          ${CMAKE_SOURCE_DIR}/src/ui/oled/ssd1312.c
      )
      target_include_directories(${EXE} BEFORE PRIVATE
          ${CMAKE_CURRENT_SOURCE_DIR}/fakes/oled
          ${CMAKE_SOURCE_DIR}/external/asf4-drivers/Config
      )
    endif()
    if(TEST_NAME STREQUAL "screen_process")
      target_include_directories(${EXE} PRIVATE ${CMAKE_SOURCE_DIR}/external/asf4-drivers/Config)
    endif()
    if(TEST_NAME STREQUAL "atecc")
      target_compile_options(${EXE} PRIVATE -ffunction-sections -fdata-sections)
      target_include_directories(${EXE} PRIVATE
          ${CMAKE_SOURCE_DIR}/external
          ${CMAKE_SOURCE_DIR}/external/cryptoauthlib/lib
      )
    endif()
    if(TEST_NAME STREQUAL "bootloader_format")
      target_sources(${EXE} PRIVATE ${CMAKE_SOURCE_DIR}/src/bootloader/bootloader_format.c)
      target_include_directories(${EXE} PRIVATE
          ${CMAKE_SOURCE_DIR}/external/asf4-drivers/hal/utils/include
      )
    endif()
    if(TEST_NAME STREQUAL "bootdata" OR TEST_NAME STREQUAL "bootdata_dev")
      target_sources(${EXE} PRIVATE ${CMAKE_SOURCE_DIR}/src/bootloader/bootdata.c)
      if(TEST_NAME STREQUAL "bootdata_dev")
        target_compile_definitions(${EXE} PRIVATE BOOTLOADER_DEVELOPMENT)
      else()
        target_compile_definitions(${EXE} PRIVATE BOOTLOADER_LOCKED)
      endif()
    endif()
    if(TEST_NAME STREQUAL "nvmctrl")
      target_sources(${EXE} PRIVATE ${CMAKE_SOURCE_DIR}/src/memory/nvmctrl.c)
      target_include_directories(${EXE} BEFORE PRIVATE
          ${CMAKE_CURRENT_SOURCE_DIR}/fakes/nvmctrl
          ${CMAKE_SOURCE_DIR}/external/asf4-drivers/hal/utils/include
      )
    endif()
    if(TEST_NAME MATCHES "^stage0_sigcheck")
      target_sources(${EXE} PRIVATE
          ${CMAKE_SOURCE_DIR}/src/bootloader/stage0/stage1_sigcheck.c
          ${CMAKE_SOURCE_DIR}/src/pukcc/curve_p256.c
      )
      target_compile_definitions(${EXE} PRIVATE PRODUCT_BITBOX_MULTI=1)
      if(TEST_NAME STREQUAL "stage0_sigcheck_dev")
        target_compile_definitions(${EXE} PRIVATE BOOTLOADER_DEVELOPMENT)
      elseif(TEST_NAME STREQUAL "stage0_sigcheck_upgrade_dev")
        target_compile_definitions(${EXE} PRIVATE BOOTLOADER_UPGRADE_DEVELOPMENT)
      endif()
      target_include_directories(${EXE} PRIVATE
          ${CMAKE_SOURCE_DIR}/external/asf4-drivers/hal/include
          ${CMAKE_SOURCE_DIR}/external/asf4-drivers/hal/utils/include
      )
    endif()
    if(TEST_NAME STREQUAL "u2f_state")
      target_include_directories(${EXE} PRIVATE
          ${CMAKE_SOURCE_DIR}/external/asf4-drivers/hal/utils/include
      )
    endif()
    if(TEST_NAME STREQUAL "stage0_descriptor")
      target_sources(${EXE} PRIVATE ${CMAKE_SOURCE_DIR}/src/bootloader/stage0/stage0_descriptor.c)
    endif()
    if(TEST_NAME STREQUAL "bootloader_upgrade_check")
      target_sources(${EXE} PRIVATE
          ${CMAKE_SOURCE_DIR}/src/bootloader_upgrade/firmware_installer_check.c
      )
      target_compile_definitions(${EXE} PRIVATE PRODUCT_BITBOX_MULTI=1)
    endif()
    if(TEST_NAME STREQUAL "sbrk")
      target_sources(${EXE} PRIVATE ${CMAKE_SOURCE_DIR}/src/platform/sbrk.c)
      target_compile_definitions(${EXE} PRIVATE _DEFAULT_SOURCE)
    endif()
    if(TEST_NAME STREQUAL "optiga_crypt")
      target_sources(${EXE} PRIVATE ${CMAKE_SOURCE_DIR}/src/optiga/pal/pal_crypt.c)
      target_link_libraries(${EXE} PRIVATE optiga)
    endif()
    if(TEST_NAME STREQUAL "optiga_event")
      target_sources(${EXE} PRIVATE
          ${CMAKE_SOURCE_DIR}/src/optiga/pal/pal_os_event.c
          ${CMAKE_SOURCE_DIR}/test/hardware-fakes/src/fake_timer.c
          ${CMAKE_SOURCE_DIR}/external/asf4-drivers/hal/utils/src/utils_list.c
      )
      target_compile_definitions(${EXE} PRIVATE _UNIT_TEST_)
      set_source_files_properties(
          ${CMAKE_SOURCE_DIR}/external/asf4-drivers/hal/utils/src/utils_list.c
          PROPERTIES COMPILE_OPTIONS -Wno-cast-qual
      )
      target_include_directories(${EXE} SYSTEM PRIVATE
          ${CMAKE_SOURCE_DIR}/external/asf4-drivers/hal/include
          ${CMAKE_SOURCE_DIR}/external/asf4-drivers/hal/utils/include
          ${CMAKE_SOURCE_DIR}/external/optiga-trust-m/include/pal
          ${CMAKE_SOURCE_DIR}/external/optiga-trust-m/include/common
      )
    endif()
    add_test(NAME test_${TEST_NAME} COMMAND ${EXE})
  endforeach()
endif()

if(${CMAKE_SYSTEM_NAME} MATCHES "Darwin")
  pkg_check_modules(HIDAPI REQUIRED hidapi)
else()
  pkg_check_modules(HIDAPI REQUIRED hidapi-hidraw)
endif()

add_library(u2f-util
  STATIC
  u2f/sha2.c
  u2f/ecc.c
  u2f/uECC.c
  u2f/u2f_util_t.c
)
target_compile_options(u2f-util PRIVATE -Wno-cast-align)
target_include_directories(u2f-util
  SYSTEM PUBLIC
  ${HIDAPI_INCLUDE_DIRS}
)
target_include_directories(u2f-util
  PUBLIC
  ${CMAKE_CURRENT_SOURCE_DIR}
)

# NOTE: we only depend on include directories and definitions from c-unit-tests_rust_c
target_link_libraries(u2f-util PUBLIC ${HIDAPI_LDFLAGS} c-unit-tests_rust_c)

# These unit tests for U2F are special because they don't call any bitbox functions directly, instead they go through hid_read/write.
# They are copied from https://github.com/google/u2f-ref-code/tree/master/u2f-tests/HID
set(U2F_TESTS
   u2f_standard
   u2f_hid
)
list(LENGTH U2F_TESTS U2F_TESTS_LEN)
foreach(TEST_NAME ${U2F_TESTS})
  set(EXE test_${TEST_NAME})

  # This tests link to our code
  add_executable(${EXE} test_${TEST_NAME}.c framework/src/mock_hidapi.c)
  target_link_libraries(${EXE} PRIVATE
    $<$<BOOL:${SANITIZE_ADDRESS}>:-fsanitize=address>
    $<$<BOOL:${SANITIZE_UNDEFINED}>:-fsanitize=undefined>
    c-unit-tests_rust_c
    u2f-util
  )
  add_test(NAME test_${TEST_NAME} COMMAND ${EXE})

  # Running these two tests require a hardware device connected and they link to the real libhidapi.
  set(EXE test_${TEST_NAME}_with_hardware)
  add_executable(${EXE} test_${TEST_NAME}.c)
  # asan must be first library in linking order
  target_link_libraries(${EXE} PRIVATE
    $<$<BOOL:${SANITIZE_ADDRESS}>:-fsanitize=address>
    $<$<BOOL:${SANITIZE_UNDEFINED}>:-fsanitize=undefined>
    u2f-util
  )
  target_compile_definitions(${EXE} PRIVATE "WITH_HARDWARE")
endforeach()
