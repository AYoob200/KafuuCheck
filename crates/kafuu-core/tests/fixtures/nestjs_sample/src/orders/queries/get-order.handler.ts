import { IQueryHandler, QueryHandler } from '@nestjs/cqrs';
import { OrdersRepository } from '../orders.repository';

export class GetOrderQuery {
  constructor(public readonly id: string) {}
}

@QueryHandler(GetOrderQuery)
export class GetOrderHandler implements IQueryHandler<GetOrderQuery> {
  constructor(private readonly ordersRepo: OrdersRepository) {}

  async execute(query: GetOrderQuery) {
    return this.ordersRepo.findById(query.id);
  }
}
