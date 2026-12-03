INCLUDE memory.x
REGION_ALIAS("FLASH", FW_FLASH);
REGION_ALIAS("RAM", SRAM12);

IMAGE_HEADER_LEN = 1024;

SECTIONS
{
  .image_header ORIGIN(FLASH) :
  {
    . = ALIGN(4);
    KEEP(*(.image_header .image_header.*));
    . = ALIGN(4);
  } > FLASH :flash
} INSERT BEFORE .vector_table;

PROVIDE(_image_payload_start = ORIGIN(FLASH) + IMAGE_HEADER_LEN);

INCLUDE bitbox03-common.ld

/* Separate SRAM slaves keep scanout and rendering from competing for the same bank. */
SECTIONS
{
  .framebuffer_sram3 ORIGIN(SRAM3) (NOLOAD) : ALIGN(64)
  {
    KEEP(*(.framebuffer.sram3));
  } > SRAM3

  .framebuffer_sram5 ORIGIN(SRAM5) (NOLOAD) : ALIGN(64)
  {
    KEEP(*(.framebuffer.sram5));
  } > SRAM5
} INSERT AFTER .got;

ASSERT(SIZEOF(.framebuffer_sram3) == 0 || SIZEOF(.framebuffer_sram3) == 750K,
       "SRAM3 must contain at most one 480x800 RGB565 framebuffer");
ASSERT(SIZEOF(.framebuffer_sram5) == 0 || SIZEOF(.framebuffer_sram5) == 750K,
       "SRAM5 must contain at most one 480x800 RGB565 framebuffer");
ASSERT(ORIGIN(RAM) + LENGTH(RAM) <= ORIGIN(SRAM3), "Application RAM overlaps SRAM3 framebuffer");
ASSERT(ORIGIN(SRAM3) + LENGTH(SRAM3) <= ORIGIN(SRAM5), "Framebuffer SRAM banks overlap");

ASSERT(ADDR(.image_header) == ORIGIN(FLASH), "
ERROR(cortex-m-rt): The image header must start at the beginning of the FLASH memory.");

ASSERT(SIZEOF(.image_header) == IMAGE_HEADER_LEN, "
ERROR(cortex-m-rt): The image header must exactly fill the reserved header space.");

ASSERT(ADDR(.vector_table) == ORIGIN(FLASH) + IMAGE_HEADER_LEN, "
ERROR(cortex-m-rt): The vector table must be placed immediately after the image header.");
