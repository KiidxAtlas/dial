// Source of demo.elf, the firmware image the crash tests look addresses up in. Rebuild with:
// riscv32-esp-elf-gcc -march=rv32imc -mabi=ilp32 -g1 -O0 -nostdlib -ffreestanding
//   -Wl,-Ttext=0x42000000 -Wl,-e,app_main -fdebug-prefix-map=$PWD=. -o demo.elf src/main.c
int read_sensor(volatile int *sensor) {
    return *sensor;
}

void app_main(void) {
    read_sensor(0);
    for (;;) {}
}
