import { Controller, Get, Post, Body, Param, UseGuards, UsePipes, ValidationPipe } from '@nestjs/common';
import { QueryBus } from '@nestjs/cqrs';
import { OrdersService } from './orders.service';
import { GetOrderQuery } from './queries/get-order.handler';

@ApiTags('Orders')
@Controller('api/orders')
@UseGuards(JwtAuthGuard)
export class OrdersController {
  constructor(
    private readonly ordersService: OrdersService,
    private readonly queryBus: QueryBus,
  ) {}

  @Get(':id')
  @ApiOperation({ summary: 'Get order by ID' })
  @ApiOkResponse({ type: OrderDto })
  async getOrder(
    @Param('id') id: string,
    @Query('includeItems') includeItems?: boolean,
  ) {
    return this.queryBus.execute(new GetOrderQuery(id));
  }

  @Post()
  @UsePipes(ValidationPipe)
  async createOrder(@Body() dto: CreateOrderDto): Promise<OrderDto> {
    const created = await this.ordersService.createOrder(dto);
    return created;
  }
}
