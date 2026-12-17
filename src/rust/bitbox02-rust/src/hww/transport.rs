// SPDX-License-Identifier: Apache-2.0

use alloc::vec::Vec;
use bitbox_u2fhid::{COMMAND_VENDOR_FIRST, ErrorCode, U2fHid, VendorCommandHandler};

use crate::hal::{Hal, Memory, System};

const HWW_CMD: u8 = COMMAND_VENDOR_FIRST + 1;

const HWW_REQ_NEW: u8 = 0;
const HWW_REQ_RETRY: u8 = 1;
const HWW_REQ_CANCEL: u8 = 2;
const HWW_REQ_RESET: u8 = 3;
const HWW_REQ_INFO: u8 = b'i';

const HWW_RSP_ACK: u8 = 0;
const HWW_RSP_NOT_READY: u8 = 1;
const HWW_RSP_BUSY: u8 = 2;
const HWW_RSP_NACK: u8 = 3;
const USB_OUTSTANDING_OP_TIMEOUT_MS: u64 = 500;

pub type HwwTransport<H> = U2fHid<HwwVendorHandler<H>>;

pub fn hww_transport<H>() -> HwwTransport<H>
where
    H: Hal + Default + 'static,
{
    U2fHid::new(HwwVendorHandler::new(H::default()))
}

fn info_response<H: Hal>(hal: &mut H) -> Vec<u8> {
    let version = crate::version::FIRMWARE_VERSION_SHORT.as_bytes();
    let mut response = Vec::with_capacity(version.len() + 5);
    response.push(version.len() as u8);
    response.extend_from_slice(version);
    response.push(match hal.memory().get_platform() {
        Ok(crate::hal::memory::Platform::BitBox02Plus) => 0x02,
        Ok(crate::hal::memory::Platform::BitBox03) => 0x03,
        _ => 0x00,
    });
    response.push(if hal.system().is_btconly() {
        0x01
    } else {
        0x00
    });
    response.push((!crate::keystore::is_locked()) as u8);
    response.push(hal.memory().is_initialized() as u8);
    response
}

async fn process_packet_with_hal<H>(usb_in: Vec<u8>) -> Vec<u8>
where
    H: Hal + Default,
{
    let mut hal = H::default();
    crate::hww::process_packet(&mut hal, usb_in).await
}

fn encode_hww_response() -> Result<Vec<u8>, ErrorCode> {
    match crate::async_usb::take_response() {
        Ok(payload) => {
            let mut response = Vec::with_capacity(payload.len() + 1);
            response.push(HWW_RSP_ACK);
            response.extend_from_slice(&payload);
            Ok(response)
        }
        Err(crate::async_usb::CopyResponseErr::NotReady) => Ok(vec![HWW_RSP_NOT_READY]),
        Err(crate::async_usb::CopyResponseErr::NotRunning) => Ok(vec![HWW_RSP_NACK]),
    }
}

pub struct HwwVendorHandler<H> {
    hal: H,
    deadline_ms: Option<u64>,
}

impl<H> HwwVendorHandler<H> {
    pub fn new(hal: H) -> Self {
        Self {
            hal,
            deadline_ms: None,
        }
    }

    fn refresh_timeout(&mut self, now_ms: u64) {
        self.deadline_ms =
            if crate::async_usb::is_idle() || crate::async_usb::waiting_for_next_request() {
                None
            } else {
                Some(now_ms.saturating_add(USB_OUTSTANDING_OP_TIMEOUT_MS))
            };
    }
}

impl<H> VendorCommandHandler for HwwVendorHandler<H>
where
    H: Hal + Default + 'static,
{
    fn handle_vendor_command(
        &mut self,
        _cid: u32,
        cmd: u8,
        payload: &[u8],
        now_ms: u64,
    ) -> Result<Vec<u8>, ErrorCode> {
        if cmd != HWW_CMD {
            return Err(ErrorCode::InvalidCmd);
        }
        if payload.is_empty() {
            return Ok(vec![HWW_RSP_NACK]);
        }

        let request = payload[0];
        let body = &payload[1..];
        if request == HWW_REQ_RESET && !body.is_empty() {
            return Ok(vec![HWW_RSP_NACK]);
        }
        match request {
            HWW_REQ_RESET => {
                if !crate::hww::reset_session(&mut self.hal) {
                    return Ok(vec![HWW_RSP_BUSY]);
                }
                self.deadline_ms = None;
                Ok(vec![HWW_RSP_ACK])
            }
            HWW_REQ_INFO => {
                // HWW_REQ_INFO is treated as a special case: it has a direct response without a
                // status code, so it can be called independently of the firmware version and
                // framing protocol. Before v7.0.0, there was no HWW framing layer, and the info
                // call was an api-call using the same 'i' OP_INFO op code byte.
                Ok(info_response(&mut self.hal))
            }
            HWW_REQ_NEW => {
                // Spawn async task, which is polled in the main loop.
                if crate::async_usb::waiting_for_next_request() {
                    crate::async_usb::on_next_request(body);
                } else if !crate::async_usb::is_idle() {
                    return Ok(vec![HWW_RSP_BUSY]);
                } else {
                    crate::async_usb::spawn(process_packet_with_hal::<H>, body);
                }
                self.refresh_timeout(now_ms);
                // Some tasks have an 'early return' path that is not blocking. We spin the task
                // once so we can return immediately in if there is an early return, so the client
                // does not have to wait ~200ms for a response that can be made available
                // immediately.
                crate::async_usb::spin();
                // Respond with NOT_READY if the async task needs more time, or ACK with the payload
                // if the task already completed.
                let response = encode_hww_response();
                self.refresh_timeout(now_ms);
                response
            }
            HWW_REQ_RETRY => {
                let response = encode_hww_response();
                self.refresh_timeout(now_ms);
                response
            }
            HWW_REQ_CANCEL => {
                // TODO: cancel async usb task.
                Ok(vec![HWW_RSP_NACK])
            }
            _ => Ok(vec![HWW_RSP_NACK]),
        }
    }

    fn tick(&mut self, now_ms: u64) {
        // Match the C transport: after an intermediate ACK there is no outstanding
        // request to time out. A new connection recovers abandoned workflows with RESET.
        if crate::async_usb::is_idle() || crate::async_usb::waiting_for_next_request() {
            self.deadline_ms = None;
            return;
        }
        if let Some(deadline_ms) = self.deadline_ms
            && now_ms > deadline_ms
            && crate::async_usb::try_cancel()
        {
            self.deadline_ms = None;
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::hal::testing::TestingHal;
    use crate::hal::{Memory, System, memory::Platform};
    use hex_lit::hex;
    use std::sync::{Mutex, MutexGuard};

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    async fn ready_task(_usb_in: Vec<u8>) -> Vec<u8> {
        vec![0xaa, 0xbb]
    }

    async fn pending_task(_usb_in: Vec<u8>) -> Vec<u8> {
        core::future::pending::<()>().await;
        unreachable!()
    }

    async fn ready_after_second_spin_task(_usb_in: Vec<u8>) -> Vec<u8> {
        let mut first_poll = true;
        core::future::poll_fn(move |_| {
            if core::mem::take(&mut first_poll) {
                core::task::Poll::Pending
            } else {
                core::task::Poll::Ready(())
            }
        })
        .await;
        vec![0xaa, 0xbb]
    }

    async fn next_request_task(usb_in: Vec<u8>) -> Vec<u8> {
        assert_eq!(usb_in, vec![0xaa]);
        let next_request = crate::async_usb::next_request(vec![0xbb]).await;
        assert_eq!(next_request, vec![0xcc]);
        vec![0xdd]
    }

    fn test_guard() -> MutexGuard<'static, ()> {
        let guard = TEST_LOCK.lock().unwrap();
        assert!(crate::async_usb::try_cancel());
        guard
    }

    fn handler() -> HwwVendorHandler<TestingHal<'static>> {
        HwwVendorHandler::new(TestingHal::new())
    }

    #[test]
    fn test_req_info() {
        let _guard = test_guard();
        let mut handler = handler();
        handler.hal.memory.set_platform(Platform::BitBox02Plus);
        handler.hal.system.set_btconly(true);
        handler.hal.memory.set_initialized().unwrap();
        let response = handler
            .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_INFO], 0)
            .unwrap();
        assert!(!response.is_empty());
        assert_eq!(
            response[0] as usize,
            crate::version::FIRMWARE_VERSION_SHORT.len()
        );
        assert_eq!(response[response.len() - 4], 0x02);
        assert_eq!(response[response.len() - 3], 0x01);
        assert_eq!(response[response.len() - 1], 0x01);
    }

    #[test]
    fn test_req_info_bitbox03() {
        let _guard = test_guard();
        let mut handler = handler();
        handler.hal.memory.set_platform(Platform::BitBox03);
        let response = handler
            .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_INFO], 0)
            .unwrap();
        assert!(!response.is_empty());
        assert_eq!(response[response.len() - 4], 0x03);
    }

    #[test]
    fn test_req_cancel() {
        let _guard = test_guard();
        crate::async_usb::spawn(pending_task, &[]);
        let mut handler = handler();
        let response = handler
            .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_CANCEL], 0)
            .unwrap();
        assert_eq!(response, vec![HWW_RSP_NACK]);
        assert!(!crate::async_usb::is_idle());
        assert!(crate::async_usb::try_cancel());
    }

    #[test]
    fn test_req_reset_session_cancels_task() {
        let _guard = test_guard();
        crate::async_usb::spawn(pending_task, &[]);
        crate::async_usb::spin();
        let mut handler = handler();
        handler.refresh_timeout(0);

        for _ in 0..2 {
            assert_eq!(
                handler
                    .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RESET], 1)
                    .unwrap(),
                vec![HWW_RSP_ACK],
            );
            assert!(crate::async_usb::is_idle());
            assert_eq!(handler.deadline_ms, None);
        }
        assert_eq!(
            handler
                .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RETRY], 2)
                .unwrap(),
            vec![HWW_RSP_NACK],
        );
    }

    #[async_test::test]
    async fn test_req_reset_and_timeout_while_guarded() {
        async fn task(_: Vec<u8>) -> Vec<u8> {
            let _outer = crate::async_usb::prevent_cancellation();
            {
                let _inner = crate::async_usb::prevent_cancellation();
                futures_lite::future::yield_now().await;
            }
            futures_lite::future::yield_now().await;
            vec![0xaa]
        }

        let _guard = test_guard();
        for retry_reset in [false, true] {
            let mut handler = handler();
            let _noise = crate::hww::tests::init_noise_ciphers();
            crate::async_usb::spawn(task, &[]);
            handler.refresh_timeout(0);
            let expired = USB_OUTSTANDING_OP_TIMEOUT_MS + 1;
            for _ in 0..2 {
                crate::async_usb::spin();
                assert_eq!(
                    handler
                        .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RESET], expired)
                        .unwrap(),
                    vec![HWW_RSP_BUSY]
                );
                handler.tick(expired);
                assert!(crate::async_usb::is_processing_request());
                assert!(crate::hww::noise::encrypt(b"response", &mut Vec::new()).is_ok());
            }
            crate::async_usb::spin();
            assert!(!crate::async_usb::is_processing_request());
            if retry_reset {
                assert_eq!(
                    handler
                        .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RESET], expired)
                        .unwrap(),
                    vec![HWW_RSP_ACK]
                );
                assert!(crate::hww::noise::encrypt(b"response", &mut Vec::new()).is_err());
            } else {
                handler.tick(expired);
            }
            assert!(crate::async_usb::is_idle());
            assert_eq!(handler.deadline_ms, None);
        }
    }

    #[test]
    fn test_req_reset_session_cancels_next_request() {
        let _guard = test_guard();
        for (collect_response, supply_request) in [(false, false), (true, false), (true, true)] {
            crate::async_usb::spawn(next_request_task, &hex!("aa"));
            crate::async_usb::spin();
            if collect_response {
                assert_eq!(crate::async_usb::take_response().unwrap(), hex!("bb"));
            }
            if supply_request {
                crate::async_usb::on_next_request(&hex!("cc"));
            }
            let mut handler = handler();
            assert_eq!(
                handler
                    .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RESET], 0)
                    .unwrap(),
                vec![HWW_RSP_ACK],
            );
            assert!(crate::async_usb::is_idle());

            // A new workflow must not see an input or response left by the previous session.
            crate::async_usb::spawn(next_request_task, &hex!("aa"));
            crate::async_usb::spin();
            assert_eq!(crate::async_usb::take_response().unwrap(), hex!("bb"));
            assert!(crate::async_usb::waiting_for_next_request());
            crate::async_usb::on_next_request(&hex!("cc"));
            crate::async_usb::spin();
            assert_eq!(crate::async_usb::take_response().unwrap(), hex!("dd"));
        }
    }

    #[test]
    fn test_req_reset_session_discards_final_response() {
        let _guard = test_guard();
        crate::async_usb::spawn(ready_task, &[]);
        crate::async_usb::spin();
        let mut handler = handler();
        assert_eq!(
            handler
                .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RESET], 0)
                .unwrap(),
            vec![HWW_RSP_ACK],
        );
        assert_eq!(
            crate::async_usb::take_response(),
            Err(crate::async_usb::CopyResponseErr::NotRunning),
        );
    }

    #[test]
    fn test_req_reset_session_rejects_payload() {
        let _guard = test_guard();
        crate::async_usb::spawn(pending_task, &[]);
        let mut handler = handler();
        assert_eq!(
            handler
                .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RESET, 0], 0)
                .unwrap(),
            vec![HWW_RSP_NACK],
        );
        assert!(!crate::async_usb::is_idle());
        assert!(crate::async_usb::try_cancel());
    }

    #[test]
    fn test_req_info_preserves_response_and_timeout() {
        let _guard = test_guard();
        crate::async_usb::spawn(next_request_task, &hex!("aa"));
        crate::async_usb::spin();
        let mut handler = handler();
        handler.refresh_timeout(0);
        let response = handler
            .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_INFO], 400)
            .unwrap();
        assert_eq!(
            response[0] as usize,
            crate::version::FIRMWARE_VERSION_SHORT.len()
        );
        assert_eq!(handler.deadline_ms, Some(USB_OUTSTANDING_OP_TIMEOUT_MS));
        // Leave the intermediate response unread: INFO must neither consume it nor keep
        // an outstanding request alive. After ACK, the next request has no deadline.
        handler.tick(USB_OUTSTANDING_OP_TIMEOUT_MS + 1);
        assert!(crate::async_usb::is_idle());
    }

    #[test]
    fn test_req_retry_ack() {
        let _guard = test_guard();
        crate::async_usb::spawn(ready_task, &[]);
        crate::async_usb::spin();

        let mut handler = handler();
        let response = handler
            .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RETRY], 0)
            .unwrap();
        assert_eq!(response, vec![HWW_RSP_ACK, 0xaa, 0xbb]);
    }

    #[test]
    fn test_req_new_routes_follow_up_request() {
        let _guard = test_guard();
        assert!(crate::async_usb::try_cancel());
        crate::async_usb::spawn(next_request_task, &[0xaa]);
        crate::async_usb::spin();

        let mut handler = HwwVendorHandler::new(TestingHal::new());
        let response = handler
            .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RETRY], 0)
            .unwrap();
        assert_eq!(response, vec![HWW_RSP_ACK, 0xbb]);
        assert!(crate::async_usb::waiting_for_next_request());

        // There is no outstanding transport request between intermediate ACKs and the
        // next host request. In particular, host passphrase input may take arbitrarily long.
        handler.tick(10_000);
        assert!(crate::async_usb::waiting_for_next_request());

        let response = handler
            .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_NEW, 0xcc], 10_001)
            .unwrap();
        assert_eq!(response, vec![HWW_RSP_ACK, 0xdd]);
        assert!(crate::async_usb::is_idle());
    }

    #[test]
    fn test_req_new_while_busy_returns_busy() {
        let _guard = test_guard();
        assert!(crate::async_usb::try_cancel());
        crate::async_usb::spawn(pending_task, &[]);

        let mut handler = HwwVendorHandler::new(TestingHal::new());
        let response = handler
            .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_NEW, 0x00], 0)
            .unwrap();
        assert_eq!(response, vec![HWW_RSP_BUSY]);
        assert!(crate::async_usb::try_cancel());
    }

    #[test]
    fn test_outstanding_request_times_out_without_retry() {
        let _guard = test_guard();
        crate::async_usb::spawn(pending_task, &[]);
        let mut handler = handler();

        let response = handler
            .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RETRY], 0)
            .unwrap();
        assert_eq!(response, vec![HWW_RSP_NOT_READY]);
        assert!(!crate::async_usb::is_idle());

        bitbox_u2fhid::VendorCommandHandler::tick(&mut handler, USB_OUTSTANDING_OP_TIMEOUT_MS + 1);
        assert!(crate::async_usb::is_idle());
    }

    #[test]
    fn test_completed_outstanding_request_times_out_without_retry() {
        let _guard = test_guard();
        crate::async_usb::spawn(ready_after_second_spin_task, &[]);
        let mut handler = handler();

        let response = handler
            .handle_vendor_command(1, HWW_CMD, &[HWW_REQ_RETRY], 0)
            .unwrap();
        assert_eq!(response, vec![HWW_RSP_NOT_READY]);

        // Finish the task without letting the host read the final response yet.
        crate::async_usb::spin();
        assert!(!crate::async_usb::is_idle());

        bitbox_u2fhid::VendorCommandHandler::tick(&mut handler, USB_OUTSTANDING_OP_TIMEOUT_MS + 1);
        assert!(crate::async_usb::is_idle());

        let response = handler
            .handle_vendor_command(
                1,
                HWW_CMD,
                &[HWW_REQ_RETRY],
                USB_OUTSTANDING_OP_TIMEOUT_MS + 1,
            )
            .unwrap();
        assert_eq!(response, vec![HWW_RSP_NACK]);

        let response = handler
            .handle_vendor_command(
                1,
                HWW_CMD,
                &[HWW_REQ_NEW],
                USB_OUTSTANDING_OP_TIMEOUT_MS + 1,
            )
            .unwrap();
        assert_eq!(response[0], HWW_RSP_ACK);
    }
}
