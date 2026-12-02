/* STM32U5G9 has an additional SRAM bank for the GPU's working memory. */
MEMORY
{
  SRAM6 (rw) : ORIGIN = 0x20270000, LENGTH = 512K
}

SECTIONS
{
  .nema_pool (NOLOAD) : ALIGN(64)
  {
    KEEP(*(.nema_pool));
  } > SRAM6
} INSERT AFTER .framebuffer_sram5;

ASSERT(ORIGIN(SRAM5) + LENGTH(SRAM5) <= ORIGIN(SRAM6), "GPU pool overlaps framebuffer SRAM");
