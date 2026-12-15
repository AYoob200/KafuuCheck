using MediatR;
using SampleApi.Data;

namespace SampleApi.Features.Orders;

public record OrderDto(Guid Id, string Number);

public record GetOrderQuery(Guid Id) : IRequest<OrderDto>;

public class GetOrderQueryHandler : IRequestHandler<GetOrderQuery, OrderDto>
{
    private readonly IOrderRepository _repo;

    public GetOrderQueryHandler(IOrderRepository repo)
    {
        _repo = repo;
    }

    public async Task<OrderDto> Handle(GetOrderQuery request, CancellationToken ct = default)
    {
        return await _repo.FindByIdAsync(request.Id, ct);
    }
}
