import { Injectable } from '@nestjs/common';

@Injectable()
export class OrdersRepository {
  constructor(private readonly prisma: PrismaService) {}

  async findById(id: string) {
    return this.prisma.order.findUnique({ where: { id } });
  }

  async create(dto: CreateOrderDto, notify: boolean = true) {
    return this.prisma.order.create({ data: { dto, notify } });
  }
}
