// SPDX-License-Identifier: Apache-2.0

#include <atecc/wake.h>
#include <driver_init.h>
#include <i2c_ecc.h>
#include <setjmp.h>
#include <stdarg.h>
#include <stddef.h>

#include <cmocka.h>

static int _wake_count;

void __wrap_rust_i2c_ecc_wake(void)
{
    _wake_count++;
}

void fake_gpio_set(int pin, const char* attribute, int value)
{
    function_called();
    assert_int_equal(pin, PIN_I2C_SDA);
    check_expected(attribute);
    check_expected(value);
}

void delay_us(uint16_t us)
{
    function_called();
    check_expected(us);
    if (us == 1) {
        assert_int_equal(fake_sercom.I2CM.INTENCLR.reg, SERCOM_I2CM_INTENCLR_MASK);
        check_expected(fake_sercom.I2CM.CTRLB.reg);
        fake_sercom.I2CM.INTFLAG.reg = mock_type(uint8_t);
        fake_sercom.I2CM.STATUS.reg = mock_type(uint16_t);
    }
}

static void _expect_sda(const char* attribute, int value)
{
    expect_function_call(fake_gpio_set);
    expect_string(fake_gpio_set, attribute, attribute);
    expect_value(fake_gpio_set, value, value);
}

static void test_atecc_wake_pulse(void** state)
{
    _expect_sda("level", 0);
    _expect_sda("direction", GPIO_DIRECTION_OUT);
    _expect_sda("function", GPIO_PIN_FUNCTION_OFF);
    expect_function_call(delay_us);
    expect_value(delay_us, us, 70);
    _expect_sda("level", 1);
    _expect_sda("direction", GPIO_DIRECTION_OFF);
    _expect_sda("pull", GPIO_PULL_OFF);
    _expect_sda("function", PINMUX_PA23D_SERCOM5_PAD0);
    atecc_wake_pulse();
}

static void test_atecc_wake_read_stale_error(void** state)
{
    i2c_ecc_init();
    uint8_t response[4] = {0};
    fake_sercom.I2CM.INTFLAG.reg = SERCOM_I2CM_INTFLAG_ERROR;
    assert_true(i2c_ecc_start(0x60, NULL, sizeof(response)));
    assert_int_equal(fake_intflag_at_start, 0);

    fake_sercom.I2CM.INTFLAG.reg = SERCOM_I2CM_INTFLAG_ERROR;
    assert_false(i2c_ecc_start(0x60, NULL, sizeof(response)));
    assert_int_equal(fake_sercom.I2CM.INTFLAG.reg, SERCOM_I2CM_INTFLAG_ERROR);
    fake_i2c->i2c_cb.error(fake_i2c, I2C_ERR_BUS);
    assert_int_equal(i2c_ecc_poll(response, sizeof(response)), I2C_ECC_ERROR);
    fake_sercom.I2CM.INTFLAG.reg = 0;
    i2c_ecc_deinit();
}

static void test_atecc_cancel_write(void** state)
{
    i2c_ecc_init();
    _wake_count = 0;
    uint8_t data = 3;
    assert_true(i2c_ecc_start(0x60, &data, 1));
    fake_sercom.I2CM.STATUS.reg = SERCOM_I2CM_STATUS_BUSSTATE(2);
    fake_sercom.I2CM.INTENCLR.reg = 0;
    expect_function_calls(delay_us, 2);
    expect_value_count(delay_us, us, 1, 2);
    expect_value(delay_us, fake_sercom.I2CM.CTRLB.reg, 0);
    will_return(delay_us, SERCOM_I2CM_INTFLAG_MB);
    will_return(delay_us, SERCOM_I2CM_STATUS_BUSSTATE(2));
    expect_value(delay_us, fake_sercom.I2CM.CTRLB.reg, SERCOM_I2CM_CTRLB_CMD(3));
    will_return(delay_us, 0);
    will_return(delay_us, SERCOM_I2CM_STATUS_BUSSTATE(1));
    i2c_ecc_cancel();
    assert_int_equal(_wake_count, 0);

    fake_sercom.I2CM.CTRLB.reg = 0;
    assert_true(i2c_ecc_start(0x60, NULL, 1));
    i2c_ecc_cancel();
    assert_int_equal(fake_sercom.I2CM.CTRLB.reg, 0);
    i2c_ecc_deinit();
}

static void test_atecc_cancel_write_stalled(void** state)
{
    i2c_ecc_init();
    uint8_t data = 3;
    assert_true(i2c_ecc_start(0x60, &data, 1));
    expect_function_calls(delay_us, 25);
    expect_value_count(delay_us, us, 1, 25);
    expect_value_count(delay_us, fake_sercom.I2CM.CTRLB.reg, 0, 25);
    will_return_count(delay_us, 0, 50);
    i2c_ecc_cancel();
    assert_true(i2c_ecc_start(0x60, NULL, 1));
    i2c_ecc_deinit();
}

static void test_atecc_transfer(void** state)
{
    i2c_ecc_init();
    _wake_count = 0;
    uint8_t data = 0;
    assert_true(i2c_ecc_start(0x60, NULL, 1));
    struct _i2c_m_msg* msg = &fake_i2c->device.service.msg;
    assert_int_equal(msg->addr, 0x60);
    assert_null(fake_timeout);
    assert_int_equal(i2c_ecc_poll(&data, 1), 1);
    msg->buffer[0] = 0x42;
    fake_i2c->i2c_cb.rx_complete(fake_i2c);
    assert_int_equal(_wake_count, 1);
    assert_int_equal(i2c_ecc_poll(&data, 1), 0);
    assert_int_equal(data, 0x42);

    assert_true(i2c_ecc_start(0x60, &data, 1));
    assert_ptr_not_equal(msg->buffer, &data);
    assert_int_equal(msg->buffer[0], 0x42);
    fake_i2c->i2c_cb.error(fake_i2c, I2C_NACK);
    assert_int_equal(_wake_count, 2);
    assert_int_equal(i2c_ecc_poll(NULL, 0), -1);
    i2c_ecc_deinit();
}

int main(void)
{
    const struct CMUnitTest tests[] = {
        cmocka_unit_test(test_atecc_wake_pulse),
        cmocka_unit_test(test_atecc_wake_read_stale_error),
        cmocka_unit_test(test_atecc_cancel_write),
        cmocka_unit_test(test_atecc_cancel_write_stalled),
        cmocka_unit_test(test_atecc_transfer),
    };
    return cmocka_run_group_tests(tests, NULL, NULL);
}
