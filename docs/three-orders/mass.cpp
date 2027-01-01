/* Weighted terminal masses for three-player push/fold.
   Independent of the solver. All monetary calculations live in review.py. */
#include <algorithm>
#include <array>
#include <cstdint>
#include <cstring>
#include <iostream>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif
#include <stdexcept>
#include <vector>

using namespace std;
using Order = array<int,3>;
static constexpr int HANDS=169, TYPES=13, LEAVES=7, P=3;
static constexpr int keys[LEAVES][P] = {
    {0, 2, 4}, {0, 2, 5}, {0, 3, 6}, {0, 3, 7},
    {1, 8,10}, {1, 8,11}, {1, 9,12}
};
// 0/1 = jam/fold on root, 2/3 = call/fold at J, 4/5 = JC,
// 6/7 = JF, 8/9 = F, 10/11 = FJ. 12 = BB option already won.
struct Profile { double move[13][HANDS]; };
using LawRow = array<uint32_t,TYPES>;
struct Marginals { double mass[LEAVES][P][HANDS][TYPES]; };
struct Permutation {
    Order index, rank_index = {};
    int as_seated[TYPES];
    void assign(const Order &pm,const vector<Order> &rank) {
        index=pm;
        for(int t=0;t<TYPES;++t){
            for(int j=0;j<P;++j) rank_index[j]=rank[t][pm[j]];
            as_seated[t]=int(find(rank.begin(),rank.end(),rank_index)-rank.begin());
            if(as_seated[t]>=TYPES)throw invalid_argument("ranking");
        }
    }
};

int main(){
    #ifdef _WIN32
    _setmode(_fileno(stdin), _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    ios::sync_with_stdio(false); cin.tie(nullptr);
    vector<Order> ranks;
    for(int i=0;i<27;++i){
        Order o={i/9,(i/3)%3,i%3};
        unsigned mask=(1u<<o[0])|(1u<<o[1])|(1u<<o[2]);
        if(mask==1||mask==3||mask==7)ranks.push_back(o);
    }
    if(ranks.size()!=TYPES)throw invalid_argument("ranking count");
    Order pm={0,1,2};
    vector<Permutation> permutations;
    do{
        Permutation p;p.assign(pm,ranks);permutations.push_back(p);
    }while(next_permutation(pm.begin(),pm.end()));
    int count=0;
    cin.read((char*)&count,sizeof(count));
    if(count<=0||count>32)throw invalid_argument("profile count");
    vector<Profile> policies(count); vector<Marginals> result(count);
    cin.read((char*)policies.data(),sizeof(Profile)*count);
    for(const auto &profile:policies){
        for(int h=0;h<HANDS;++h){
            if(profile.move[12][h]!=1)throw invalid_argument("forced win");
            for(int i=0;i<12;i+=2){
                double a=profile.move[i][h],b=profile.move[i+1][h];
                if(!(a>=0&&b>=0&&a+b>1-2e-15&&a+b<1+2e-15))throw invalid_argument("policy");
            }
        }
    }
    uint64_t full=0, permitted=0, all=0;
    for(int k=0;k<HANDS;++k)for(int j=0;j<=k;++j)for(int i=0;i<=j;++i){
        LawRow law;
        cin.read((char*)law.data(),sizeof(law));if(!cin)throw invalid_argument("short law");
        uint64_t deals=0;for(auto u:law)deals+=u;
        if(deals%1370754)throw invalid_argument("incomplete board mass");
        int sorted[P]={i,j,k};
        for(const auto &p:permutations){
            const auto &u=p.index;
            int a=sorted[u[0]],b=sorted[u[1]],c=sorted[u[2]];
            if((a==b && u[0]>u[1])||(b==c && u[1]>u[2])||(a==c && u[0]>u[2]))continue;
            ++all; if(!deals)continue; ++permitted;full+=deals;
            double n[TYPES];
            for(int t=0;t<TYPES;++t)n[p.as_seated[t]]=law[t];
            for(int d=0;d<count;++d){
                const auto &m=policies[d].move;
                for(int l=0;l<LEAVES;++l){
                    const double x=m[keys[l][0]][a],y=m[keys[l][1]][b],z=m[keys[l][2]][c];
                    // Remove the subject's own action, preserving both opponents'
                    // card-dependent choices, including informative folds.
                    auto &v=result[d].mass[l];
                    for(int t=0;t<TYPES;++t){
                        v[0][a][t]+=n[t]*(y*z);
                        v[1][b][t]+=n[t]*(x*z);
                        v[2][c][t]+=n[t]*(x*y);
                    }
                }
            }
        }
    }
    if(cin.peek()!=EOF||all!=4826809||permitted!=4825860||
       full!=uint64_t(1326)*1225*1128*1370754)throw invalid_argument("mass");
    cout.write((const char*)result.data(),sizeof(Marginals)*count);
}

