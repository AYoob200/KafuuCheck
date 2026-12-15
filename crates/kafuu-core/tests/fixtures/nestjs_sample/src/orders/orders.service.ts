import { Injectable } from '@nestjs/common';
import { OrdersRepository } from './orders.repository';

export enum OrderStatus {
  Pending = 'PENDING',
  Paid = 'PAID',
}

export class CreateOrderDto {
  @IsNotEmpty()
  @MinLength(3)
  number: string;

  @IsOptional()
  notes?: string;
}

@Injectable()
export class OrdersService {
  constructor(private readonly ordersRepo: OrdersRepository) {}

  async createOrder(dto: CreateOrderDto, notify: boolean = true) {
    return this.ordersRepo.create(dto, notify);
  }
}
