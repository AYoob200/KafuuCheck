import { Injectable } from '@nestjs/common';
import { OrdersRepository } from './orders.repository';

@Injectable()
export class OrdersService {
  constructor(private readonly ordersRepo: OrdersRepository) {}

  async createOrder(dto: CreateOrderDto, notify: boolean = true) {
    return this.ordersRepo.create(dto, notify);
  }
}
